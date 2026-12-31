import XCTest

/// The steps around the menu of a message, the bars of the quotes and the page of "Select text…". No failure holds a
/// word of a message.
extension Walk {
    // The menu

    /// An entry of it, by the key of its words: the system drops identifiers in a menu.
    enum Choice: String, CaseIterable {
        case thread = "room_timeline.act_reply_thread"
        case quote = "room_timeline.act_quote"
        case reactions = "room_timeline.act_reactions"
        case copy = "room_timeline.act_copy_text"
        case select = "mobile.room.select_text"
        /// Of a message with one file.
        case share = "mobile.files.share_file"
        case link = "room_timeline.act_copy_link"
        case edit = "room_timeline.act_edit"
        case pin = "room_timeline.act_pin"
        case unpin = "room_timeline.act_unpin"
        case star = "room_timeline.act_star"
        case unstar = "room_timeline.act_unstar"
        case unread = "room_timeline.act_mark_unread"
        case follow = "room_timeline.act_follow"
        case unfollow = "room_timeline.act_unfollow"
        case report = "room_timeline.act_report"
        case reportUser = "moderation.act_report_user"
        case delete = "room_timeline.act_delete"
        /// The core has not answered in time.
        case more = "room_timeline.more"
    }

    func entry(_ choice: Choice) throws -> XCUIElement { app.buttons[try words(choice.rawValue)].firstMatch }

    /// What the open menu shows, from its first to its last entry, without the reactions; empty: there is none.
    func choices() throws -> [Choice] { try menu().choices }

    private var isMenuOpen: Bool { (try? menu().isOpen) == true }

    /// A long press on `point`, else in the middle of what is seen of the line, for longer than the system needs.
    func openMenu(_ line: String, at point: CGPoint? = nil) async throws {
        let place = try point ?? middle(of: line)
        app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: place.x, dy: place.y)).press(forDuration: 1)
        try await need("no menu of \(line)") { isMenuOpen }
    }

    private func middle(of line: String) throws -> CGPoint {
        let now = try frame
        guard let shown = now.line(line), let free = now.free else { throw Stuck(what: "\(line) is not on screen") }
        let (top, bottom) = (max(shown.top, free.lowerBound), min(shown.bottom, free.upperBound))
        guard bottom - top >= 20 else { throw Stuck(what: "too little is seen of \(line)") }
        return CGPoint(x: window.width * 0.4, y: (top + bottom) / 2)
    }

    /// By a tap beside it, which does nothing else.
    func closeMenu() async throws {
        app.windows.firstMatch.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 6, dy: 130)).tap()
        try await needMenuGone()
    }

    func needMenuGone() async throws {
        try await need("the menu stays") { !isMenuOpen }
        try await needPageRest()
    }

    func choose(_ choice: Choice) async throws {
        if isLargest { try await reachEntry(choice) }
        try await touch(try entry(choice), choice.rawValue)
        try await need("the menu stays after a choice") { !isMenuOpen }
    }

    /// In every frame the reading was told that the list is before the person's eyes: a "hidden" under a menu would end
    /// the viewing, and the line over the unread messages would move.
    func expectNeverHidden(
        _ seen: [FrameLog.Frame], _ what: String, file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let pages = seen.compactMap(\.writing)
        XCTAssertEqual(pages.count, seen.count, "\(what): frames without the page", file: file, line: line)
        let hidden = seen.first { frame in
            guard let page = frame.writing else { return true }
            return !page.hasAppeared || !page.isInKeyWindow || page.isInTransition || page.isPresentedOver
        }
        XCTAssertNil(
            hidden, "\(what): hidden in frame \(hidden?.number ?? 0): \(String(describing: hidden?.writing))",
            file: file, line: line)
        try note("hidden", what, "\(seen.count) frames that differ, \(hidden == nil ? "never" : "at times")")
    }

    // The bars

    func bar(_ number: Int) -> XCUIElement { element("composer.quote.\(number)") }

    var bars: Int { (1...20).first { !bar($0).exists }.map { $0 - 1 } ?? 20 }

    func needBars(_ count: Int) async throws {
        try await need("not \(count) quotes over the field, but \(bars)") { bars == count }
        try await needPageRest()
    }

    /// By the menu; the bar comes last.
    func quote(_ line: String) async throws {
        let before = bars
        try await openMenu(line)
        try await choose(.quote)
        try await needBars(before + 1)
    }

    func removeQuote(_ number: Int) async throws {
        let before = bars
        try await touch(button("composer.quote.\(number).remove"), "composer.quote.\(number).remove")
        try await needBars(before - 1)
    }

    /// The text as it goes to the server: a line with the link of each quoted message, in this order, and the words.
    static func quoting(
        _ ids: [String], in room: String, of server: Mock.Server, _ text: String
    ) -> String {
        (ids.map { "[ ](\(server.address)/channel/\(room)?msg=\($0))" } + [text]).joined(separator: "\n")
    }

    /// How often a page of messages was asked for.
    func pages(_ server: Mock.Server) async throws -> Int {
        try await mock.requests(server).filter { $0.hasSuffix("rooms.history") }.count
    }

    // The pasteboard and the page of a text

    /// Into the empty field, by the system's menu; the keyboard is open. Gives what stands there then. On a slow machine
    /// the system has closed its menu after a tap on "Paste" and pasted nothing: only then there is one more try, with a
    /// line in `audit.txt`.
    func paste() async throws -> String {
        let paste = app.menuItems["Paste"].firstMatch
        func choose() async throws {
            field.press(forDuration: 1.2)
            try await need(paste, "\"Paste\"")
            try await restingFrame(of: paste, "\"Paste\"")
            paste.tap()
        }
        func steps() -> String { frames?.last?.writing?.pastes.joined(separator: "; ") ?? "-" }
        try await choose()
        if try await !wait(20, { !typed.isEmpty }), !paste.exists {
            try note("paste", "chosen again", "nothing came after the finger at \(fingers.last ?? "-")", steps())
            try await choose()
            if try await !wait(20, { !typed.isEmpty }) { try note("paste", "nothing came again", steps()) }
        }
        try await need("nothing is pasted") { !typed.isEmpty }
        return typed
    }

    var textPage: XCUIElement { app.textViews["text.words"].firstMatch }

    func openTextPage(_ line: String) async throws {
        try await openMenu(line)
        try await choose(.select)
        try await need(textPage, "text.words")
        try await restingFrame(of: textPage, "text.words")
    }

    func closeTextPage() async throws {
        try await touch(button("text.close"), "text.close")
        try await need("the page of a text stays") { !textPage.exists }
        try await needPageRest()
    }
}
