import XCTest

/// Pass 11: finding a room, by the search, by the display's choices, by its picture and by a link. One
/// sequence per test, each from a fresh start on a server of its own.
final class FindWalk: WalkCase {
    /// What "le" finds in the scene `rooms`: by the names that show, and by the user names.
    private static let found = [
        "section.teams", "room.demo-mobile", "section.channels", "room.demo-releases", "section.direct_messages",
        "room.demo-dm-leo", "room.demo-dm-leo-priya",
    ]

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    private func enter() async throws -> (Walk, Mock.Server) {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try walk.expectTop("section.favorites")
        walk.avatars = ServerAvatars(server: server)
        return (walk, server)
    }

    /// What counts as the system's search, on trees with the frames that iOS 26.5 and 27 give. Nothing of ours may
    /// hide in it: the walks ask no size of these.
    @MainActor
    func testWhatIsTheSearch() {
        func tree(_ field: Made, _ others: Made...) -> Shown {
            Shown(Made(.application, holds: [Made(.window, holds: [Made(.other, holds: [field])] + others)]))
        }
        let clear = Made(.button, "Clear text", CGRect(x: 290.7, y: 493.7, width: 19.7, height: 19))
        let close = CGRect(x: 347, y: 484, width: 38, height: 38)
        let frame = CGRect(x: 17, y: 484, width: 308, height: 38)
        let field = Made(.searchField, "Search", frame, holds: [clear])

        let before27 = tree(field, Made(.other, holds: [Made(.button, "close", close)]))
        XCTAssertEqual(before27.search.map(\.label), ["Search", "Clear text", "close"])
        XCTAssertEqual(before27.controls, [])
        let since27 = tree(
            Made(.searchField, "Search", CGRect(x: 8, y: 500, width: 326, height: 28)),
            Made(.toolbar, holds: [Made(.button, "close", CGRect(x: 351, y: 495, width: 38, height: 38))]))
        XCTAssertEqual(since27.search.map(\.label), ["Search", "close"])

        for (what, button) in [
            ("one of ours", Made(.button, "Ours", id: "ours", close)),
            ("one on another line", Made(.button, "Other", close.offsetBy(dx: 0, dy: -60))),
            ("one far to the right", Made(.button, "Other", close.offsetBy(dx: 30, dy: 0))),
            ("one to the left", Made(.button, "Other", CGRect(x: 0, y: 484, width: 10, height: 38))),
            ("a link", Made(.link, "Other", close)),
        ] {
            XCTAssertEqual(tree(field, button).controls.count, 1, what)
        }
        let ours = tree(
            Made(.searchField, "Search", id: "ours", frame, holds: [Made(.button, "Clear", id: "clear", clear.frame)]))
        XCTAssertEqual(ours.controls.map(\.id), ["ours", "clear"])
        let inside = tree(Made(.searchField, "Search", frame, holds: [Made(.button, "Ours", id: "ours", clear.frame)]))
        XCTAssertEqual(inside.controls.map(\.id), ["ours"])
    }

    /// The empty places for suggestions over the turned keyboard have no words, and are buttons now and then. One
    /// beside their bar, one with words and one of ours are not the keyboard's.
    @MainActor
    func testWhatIsTheKeyboard() {
        let bar = CGRect(x: 75, y: 194, width: 724, height: 44)
        let place = CGRect(x: 557.6666666666667, y: 194, width: 241.33333333333337, height: 44)
        let ours = Made(.button, "Ours", id: "ours", CGRect(x: 75, y: 60, width: 44, height: 44))
        let suggestions = Made(.other, id: "SystemInputAssistantView", bar, holds: [Made(.button, "", place)])
        let keyboard = Made(.window, holds: [suggestions, Made(.keyboard)])
        let shown = Shown(Made(.application, holds: [Made(.window, holds: [ours]), keyboard]))
        XCTAssertEqual(shown.suggestions, [bar])
        func isKeyboard(_ made: Made) -> Bool { shown.isKeyboard(Shown.Part(made)) }
        XCTAssertTrue(isKeyboard(Made(.other, "", place)))
        XCTAssertTrue(isKeyboard(Made(.button, "", place)))
        XCTAssertFalse(isKeyboard(Made(.other, "", place.offsetBy(dx: 1, dy: 0))))
        XCTAssertFalse(isKeyboard(Made(.other, "", place.offsetBy(dx: 0, dy: -44))))
        XCTAssertFalse(isKeyboard(Made(.other, "Words", place)))
        XCTAssertFalse(isKeyboard(Made(.other, "", id: "ours", place)))
        XCTAssertFalse(isKeyboard(Made(.textField, "", place)))
        XCTAssertFalse(isKeyboard(ours))
        // By the bar alone, in a window that is not known as the keyboard's, and by the frame of its live element.
        XCTAssertTrue(Shown(suggestions).isKeyboard(Shown.Part(Made(.other, "", place))))
        XCTAssertTrue(Shown.Part(Made(.other, "", place)).isEmptySuggestion(in: bar))
        XCTAssertFalse(Shown.Part(Made(.other, "Words", place)).isEmptySuggestion(in: bar))
        XCTAssertFalse(Shown.Part(Made(.other, "")).isEmptySuggestion(in: .zero))
    }

    /// Its button and the texts in its lines, not a message under it or beside it.
    @MainActor
    func testWhatIsTheStrip() {
        let line = CGRect(x: 16, y: 122, width: 260, height: 54)
        let shown = Shown(Made(.application, holds: [Made(.other, "Connection lost", id: "strip.0", line)]))
        func isStrip(_ made: Made) -> Bool { shown.isInStrip(Shown.Part(made)) }
        XCTAssertTrue(isStrip(Made(.staticText, "Next attempt", CGRect(x: 16, y: 158, width: 170, height: 18))))
        XCTAssertTrue(isStrip(Made(.button, "Retry", id: "strip.retry", CGRect(x: 288, y: 127, width: 98, height: 44))))
        XCTAssertFalse(isStrip(Made(.staticText, "Words", CGRect(x: 16, y: 170, width: 170, height: 18))))
        XCTAssertFalse(isStrip(Made(.staticText, "Words", CGRect(x: 60, y: 122, width: 330, height: 18))))
        XCTAssertFalse(isStrip(Made(.staticText, "Words", id: "ours", line)))
        XCTAssertFalse(isStrip(Made(.button, "Words", line)))
    }

    /// The keyboard over the rooms, a match, no match, clear, cancel: the list as it was, with its folds.
    @MainActor
    func testFilter() async throws {
        let (walk, server) = try await enter()
        try await walk.toggle("teams", folded: true)
        let before = try walk.rooms.lines
        try await walk.openSearch()
        XCTAssertEqual(try walk.rooms.lines, before, "the search moves the rows")
        try await walk.shoot("filter-01-open")

        try await walk.search("le")
        // A fold from before hides no match.
        try await walk.needLines(Self.found)
        try walk.expectTop("section.teams")
        for row in SceneRow.sections.flatMap(\.rows) where Self.found.contains("room.\(row.id)") {
            XCTAssertEqual(walk.element("room.\(row.id)").label, try walk.spoken(row).label)
        }
        try await walk.shoot("filter-02-match")

        try await walk.search("zz")
        try await walk.need(walk.element("rooms.none"), "rooms.none")
        XCTAssertEqual(walk.element("rooms.none").label, try walk.words("mobile.rooms.none_match"))
        XCTAssertFalse(walk.element("rooms.empty").exists, "\"No conversations yet\" in a search")
        try await walk.shoot("filter-03-none")

        try await walk.clearSearch()
        try await walk.need("not all rooms after the search was cleared") { (try? walk.rooms.lines) == before }
        XCTAssertNotNil(walk.keyboard, "the search ends when it is cleared")
        try await walk.cancelSearch()
        XCTAssertEqual(try walk.rooms.lines, before, "the list after the search")
        try await walk.shoot("filter-04-cancelled")
        try await walk.expectNothingRead(server)
    }

    /// A room's page and the display's sheet over a search: the same text and rows afterwards.
    @MainActor
    func testFilterStays() async throws {
        let (walk, server) = try await enter()
        try await walk.openSearch()
        try await walk.search("le")
        try await walk.needLines(Self.found)
        let before = try walk.rooms.lines
        walk.element("room.demo-releases").tap()
        try await walk.needPlace("releases")
        try await walk.needRead(server, "demo-releases")
        try await walk.goBack()
        let lines = before.map { $0.id == "room.demo-releases" ? $0.asRead : $0 }
        try await walk.expectSearch("le", lines, after: "a room's page")

        try await walk.openDisplay()
        try await walk.shoot("stays-01-sheet")
        try await walk.closeDisplay()
        try await walk.expectSearch("le", lines, after: "the sheet")
        try await walk.shoot("stays-02-after-sheet")

        try await walk.leaveApp(server)
        walk.app.activate()
        try await walk.needSockets(server, live: 1)
        try await walk.needLiveRooms()
        try await walk.expectSearch("le", lines, after: "the background")
        try await walk.cancelSearch()
        try walk.expectTop("section.favorites")
        // Its one unread message stood on screen.
        try await walk.expectOnlyRead(server, ["demo-releases"])
    }

    /// Before the first load there is nothing to search: neither "nothing found" nor "no conversations".
    @MainActor
    func testSearching() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState(), rooms: .hold)
        try await walk.openSearch()
        try await walk.search("le")
        try await walk.need(walk.element("rooms.searching"), "rooms.searching")
        XCTAssertEqual(walk.element("rooms.searching").label, try walk.words("sidebar.thread_loading"))
        let isTold = try await walk.wait(3) {
            walk.element("rooms.none").exists || walk.element("rooms.empty").exists
        }
        XCTAssertFalse(isTold, "an answer before the rooms were loaded")
        // The app gives the load up after 60 seconds.
        try await walk.shoot("searching", audited: true, still: false)
        try await walk.mock.answer(server, on: .rooms, how: .ok)
        try await walk.needLines(Self.found)
        XCTAssertFalse(walk.element("rooms.searching").exists, "the bar stays")
        try await walk.expectNothingRead(server)
    }

    /// Every choice, seen in the list behind the sheet at once and in the whole list after it.
    @MainActor
    func testDisplay() async throws {
        let (walk, server) = try await enter()
        var display = Display()
        try await expect(display, walk, "newest")

        try await walk.expectTakesTaps(
            "rooms.display", isOpen: { walk.button("display.close").exists }, close: { try await walk.closeDisplay() })
        try await walk.openDisplay()
        try await expectCloseTakesTaps(walk)
        for (id, order, name) in [
            ("display.oldest", Display.Order.oldest, "oldest"),
            ("display.alphabetical", .alphabetical, "alphabetical"), ("display.newest", .newest, "newest again"),
        ] {
            try await walk.choose(id)
            display.order = order
            try await expect(display, walk, name)
            try await walk.openDisplay()
        }
        try await walk.turn("display.unread-first", on: true)
        display.unreadFirst = true
        try await expect(display, walk, "unread first", picture: "display-01-unread")
        try await walk.openDisplay()
        try await walk.turn("display.group-by-type", on: false)
        display.groupsByType = false
        try await expect(display, walk, "unread first, no groups")
        try await walk.openDisplay()
        try await walk.turn("display.unread-first", on: false)
        display.unreadFirst = false
        try await expect(display, walk, "no groups", picture: "display-02-no-groups")
        try await walk.openDisplay()
        try await walk.turn("display.group-by-type", on: true)
        try await expect(Display(), walk, "as at first")
        try await walk.expectNothingRead(server)
    }

    /// Whose names the direct messages have. The server is set to real names.
    @MainActor
    func testNames() async throws {
        let (walk, server) = try await enter()
        let people = [("demo-dm-priya", "Priya Raman", "priya"), ("demo-dm-tomas", "Tomás Novak", "tomas")]
        try await walk.reachRow("room.demo-dm-tomas")
        for (id, isReal) in [
            ("display.usernames", false), ("display.real-names", true), ("display.usernames", false),
            ("display.server-names", true),
        ] {
            try await walk.openDisplay()
            try await walk.choose(id)
            try await walk.closeDisplay()
            for (rid, real, user) in people {
                try await walk.reachRow("room.\(rid)")
                try await walk.need("another name after \(id)") {
                    let words = walk.element("room.\(rid)").label.components(separatedBy: ", ")
                    return words.contains(isReal ? real : user) && !words.contains(isReal ? user : real)
                }
            }
            if id == "display.real-names" { try await walk.shoot("names-01-real") }
        }
        try await walk.expectNothingRead(server)
    }

    /// The server's letters, a picture, and what stands where it has none; then somebody changes theirs.
    @MainActor
    func testPictures() async throws {
        let (walk, server) = try await enter()
        try await walk.shoot("pictures-01-top")
        let leo = "room.demo-dm-leo"
        try await walk.reachRow(leo)
        try await walk.shoot("pictures-02-leo")
        for look in [Mock.Look.letter, .notFound, .png] {
            // The audit of the picture before changes the text size, and the list may come back to another place.
            var frame = CGRect.null
            try await walk.need("the list does not come to rest") {
                let last = frame
                frame = walk.element(leo).frame
                return frame == last
            }
            try await walk.mock.avatar(server, of: "leo", look)
            walk.avatars?.looks["leo"] = look
            try await walk.needAvatars()
            XCTAssertEqual(walk.element(leo).frame, frame, "the row moves with its picture")
            if look == .letter { try await walk.shoot("pictures-03-changed") }
        }
        try await walk.expectNothingRead(server)
    }

    /// Links to rooms of the workspace that shows, over all that can lie over its list.
    @MainActor
    func testLinks() async throws {
        let (walk, server) = try await enter()
        try walk.openLink(to: "rid=demo-design", of: server)
        try await walk.needPlace("design")
        // Not left before: a page that goes at once shows nobody its messages.
        try await walk.needRead(server, "demo-design")
        // From one room's page to another's, by the name in the path.
        try walk.openLink(to: "path=direct/leo", of: server)
        try await walk.needPlace("Leo Fischer")
        try await walk.goBack()
        try walk.expectTop("section.favorites")

        try await walk.openSearch()
        try await walk.search("le")
        try await walk.needLines(Self.found)
        try walk.openLink(to: "rid=demo-random", of: server)
        try await walk.needPlace("random")
        try await walk.shoot("links-01-room")
        try await walk.goBack()
        try await walk.needNoSearch()
        try walk.expectTop("section.favorites")

        try await walk.openDisplay()
        try walk.openLink(to: "path=channel/releases", of: server)
        try await walk.needNoDisplay()
        try await walk.needPlace("releases")
        try await walk.needRead(server, "demo-releases", after: 1)
        try await walk.goBack()

        try await walk.openMenu()
        try walk.openLink(to: "rid=demo-design", of: server)
        try await walk.needNoMenu()
        try await walk.needPlace("design")
        try await walk.goBack()

        // Whoever is asked whether to leave is not taken away: the question stays, and the link waits for the
        // answer.
        try await walk.openMenu()
        try await walk.pick("status_menu.remove_server")
        try await walk.needAlert("app.remove_title")
        try walk.openLink(to: "rid=demo-design", of: server)
        let isGone = try await walk.wait(4) { !walk.app.alerts.firstMatch.exists }
        XCTAssertFalse(isGone, "the link takes the question away")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
        try await walk.needPlace("design")
        try await walk.goBack()
        try walk.expectTop("section.favorites")
        // Each by its one unread message, which stood on screen; the others were read before.
        try await walk.expectOnlyRead(server, ["demo-design", "demo-releases"])
    }

    /// A room that is not in the list: the search is left, and a message says so above the field.
    @MainActor
    func testUnknownRoom() async throws {
        let (walk, server) = try await enter()
        try await walk.openSearch()
        try await walk.search("le")
        try await walk.needLines(Self.found)
        try walk.openLink(to: "rid=nobody", of: server)
        try await walk.expectMessage("mobile.link.room_not_found")
        XCTAssertLessThanOrEqual(
            walk.element("message.text").frame.maxY, walk.searchField.frame.minY - 10, "the message over the field")
        try await walk.shoot("unknown-01-message", audited: true)
        try await walk.needNoSearch()
        try walk.expectTop("section.favorites")
        XCTAssertFalse(walk.element("room.title").exists, "a page of a room that is not there")
        try await walk.needMessageToGo()
        try await walk.expectNothingRead(server)
    }

    /// A link to a room of the workspace that does not show.
    @MainActor
    func testOtherWorkspace() async throws {
        let walk = try Walk(self)
        let first = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try await walk.openMenu()
        try await walk.pick("rail.add_server")
        let second = try await walk.mock.start(scene: "rooms")
        try await walk.add(second)
        try await walk.signIn()
        // Two of one name are called by their addresses.
        walk.site = second.address
        try await walk.needRoomsTitle()
        try await walk.refuseSaving()
        try await walk.needLiveRooms()

        try walk.openLink(to: "path=channel/design", of: first)
        try await walk.needPlace("design")
        try await walk.needRead(first, "demo-design")
        // With the finger, which draws the rooms before the page has gone.
        try await walk.swipeBack(whole: false)
        try await walk.swipeBack()
        walk.site = first.address
        try await walk.needRoomsTitle()
        try walk.expectTop("section.favorites")
        try await walk.shoot("other-01-rooms", audited: true)
        // The app knows that the page has gone: another one opens.
        try await walk.openAccount()
        try await walk.goBack()
        try await walk.expectOnlyRead(first, ["demo-design"])
        try await walk.expectNothingRead(second)
    }

    /// The first lines behind the open sheet, then the sheet closed and the whole list.
    @MainActor
    private func expect(_ display: Display, _ walk: Walk, _ what: String, picture: String? = nil) async throws {
        let ids = display.ids
        if walk.hasSheet {
            var seen: [String] = []
            let follows = try await walk.wait(20) {
                seen = Array(walk.linesBehind.prefix(4))
                return seen == Array(ids.prefix(4))
            }
            XCTAssertTrue(follows, "the list behind the sheet, \(what): \(seen)")
            if let picture { try await walk.shoot("\(picture)-sheet") }
            try await walk.closeDisplay()
        }
        try walk.expectTop(ids[0])
        if let picture { try await walk.shoot(picture) }
        let whole = try await walk.wholeList().map(\.id)
        XCTAssertEqual(whole, ids, what)
        walk.tapStatusBar()
        try await walk.need("the clock does not lead to the top") { (try? walk.rooms)?.first?.id == ids[0] }
    }

    /// The tree gives "Close" less than 44 points: all of that takes a tap. What is drawn around it, 20 points from
    /// the middle, does so too since iOS 27.
    @MainActor
    private func expectCloseTakesTaps(_ walk: Walk) async throws {
        func tap(at height: (CGRect) -> CGFloat) {
            let frame = walk.button("display.close").frame
            walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: frame.midX, dy: height(frame))).tap()
        }
        for height in [{ $0.minY + 3 }, { $0.maxY - 3 }] as [(CGRect) -> CGFloat] {
            tap(at: height)
            try await walk.needNoDisplay()
            try await walk.openDisplay()
        }
        for distance in [-20.0, 20] {
            tap { $0.midY + distance }
            if Walk.isBefore27, try await !walk.wait(5, { !walk.button("display.close").exists }) {
                try walk.note("display.close", "a tap \(distance) points from the middle does not close the sheet")
                continue
            }
            try await walk.needNoDisplay()
            try await walk.openDisplay()
        }
    }

    override func tearDown() { Walk.end() }
}
