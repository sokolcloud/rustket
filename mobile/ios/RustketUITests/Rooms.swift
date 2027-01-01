import XCTest

/// The steps of the rooms' walks. The rooms are the mock's invented ones: a failure may name them.
extension Walk {
    // Getting there

    func roomsTitle(_ workspace: String) throws -> String { "\(try words("room_composer.ac.rooms")), \(workspace)" }

    /// Signed in for the first time to a new server with the content of `scene`; `how`: how it answers for
    /// the rooms from then on.
    func enterRooms(
        _ scene: String, state: String, rooms how: Mock.How = .ok, file: StaticString = #filePath, line: UInt = #line
    ) async throws -> Mock.Server {
        now = Self.monday
        let server = try await addWorkspace(scene, state: state)
        if how != .ok { try await mock.answer(server, on: .rooms, how: how) }
        try await signIn()
        try await needRoomsTitle()
        try await refuseSaving()
        return server
    }

    func needRoomsTitle() async throws {
        let title = try roomsTitle(site)
        try await need("no title of the rooms") {
            element("rooms.title").exists && element("rooms.title").label == title
        }
    }

    /// The rooms are there and live: one's own status is told only then.
    func needLiveRooms() async throws {
        let online = try words("mobile.account.open", ["status": words("status_menu.online")])
        try await need("the rooms are not live", timeout: 60) {
            button("rooms.account").exists && button("rooms.account").label == online && !hasStrip
        }
    }

    /// Whether the account's button tells no status, as while the rooms are not live.
    func expectNoStatus(file: StaticString = #filePath, line: UInt = #line) throws {
        XCTAssertEqual(
            button("rooms.account").label, try words("account.title"), "a status that is not known", file: file,
            line: line)
    }

    func openAccount() async throws {
        try await tap("rooms.account")
        try await need(element("home.user"), "home.user")
    }

    /// Back at the rooms, with the bar's button.
    func goBack() async throws {
        let back = app.navigationBars.buttons.firstMatch
        try await need(back, "way back")
        try await touch(back, "way back")
        try await need("no way back to the rooms") {
            element("rooms.title").exists && !element("home.user").exists && !element("room.title").exists
        }
    }

    /// The page under a finger from the screen's edge: back at the rooms, or let go of too early, and it stays. That
    /// finger is slow all the way: at twice the usual speed it flings the page away, with a rest at its end or not, and
    /// a slow machine can take the usual one for that.
    func swipeBack(whole: Bool = true) async throws {
        let from = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0.5))
        let to = app.coordinate(withNormalizedOffset: CGVector(dx: whole ? 0.95 : 0.3, dy: 0.5))
        from.press(
            forDuration: 0.05, thenDragTo: to, withVelocity: whole ? .default : 80,
            thenHoldForDuration: whole ? 0 : 0.4)
        guard whole else {
            return try await need("the page went, though the finger let go too early") {
                element("room.title").exists && !element("rooms.title").exists
            }
        }
        try await need("no way back to the rooms") {
            element("rooms.title").exists && !element("room.title").exists
        }
    }

    // What shows

    var rooms: RoomsShown {
        get throws { RoomsShown(try app.snapshot()) }
    }

    /// The bar over the page, or over the sheet that covers it; nil on a screen without one.
    var bar: CGRect? {
        let bar = hasSheet ? sheetBar : app.navigationBars.firstMatch
        return bar.exists ? bar.frame : nil
    }

    var stripOverRooms: CGRect? { hasStrip ? (try? rooms)?.stripOverRooms : nil }

    var hasStrip: Bool { element("strip.0").exists }

    /// The words of the strip's lines from the first on, each with its countdown. Of one snapshot: a line may
    /// go at any moment.
    var strip: [String] {
        guard let snapshot = try? app.snapshot() else { return [] }
        func words(_ id: String, in element: any XCUIElementSnapshot) -> String? {
            if element.identifier == id { return element.label }
            return element.children.lazy.compactMap { words(id, in: $0) }.first
        }
        return Array((0..<3).lazy.map { words("strip.\($0)", in: snapshot) }.prefix { $0 != nil }.compactMap(\.self))
    }

    /// The seconds until the next try; nil while no line counts.
    func countdown() throws -> Int? {
        let beginning = try beginning("mobile.connection.next_attempt")
        for line in strip {
            guard let place = line.range(of: beginning) else { continue }
            return Int(line[place.upperBound...].prefix(while: \.isNumber))
        }
        return nil
    }

    /// The strip counts, and there is time enough before it changes.
    @discardableResult
    func needCountdown(atLeast seconds: Int) async throws -> Int {
        var last: Int?
        // The pauses double, each times 0.5 to 1.
        try await need("no pause of \(seconds) s before the next try", timeout: 150) {
            last = try? countdown()
            return last.map { $0 >= seconds } ?? false
        }
        return last ?? 0
    }

    /// Before a tap on a room without a server. The strip has its reason only after a try that failed: it is higher then,
    /// the rooms go down with it, and a tap on a row that goes from under the finger opens nothing.
    func needStillRooms() async throws { try await needCountdown(atLeast: 4) }

    /// The line that says when the rooms were saved: `updating` while the app connects, else that it cannot.
    func expectSaved(_ number: Int, updating: Bool, file: StaticString = #filePath, line: UInt = #line) throws {
        let beginning = try beginning(updating ? "cache.updating_from" : "mobile.cache.saved_from")
        let strip = strip
        XCTAssertTrue(
            strip.indices.contains(number) && strip[number].hasPrefix(beginning), "no line about the saved rooms",
            file: file, line: line)
    }

    /// The first line of the list stands right under the bar and what lies there, and is `id`.
    func expectTop(_ id: String, file: StaticString = #filePath, line: UInt = #line) throws {
        let rooms = try rooms
        XCTAssertEqual(rooms.lines.first?.id, id, "the first line", file: file, line: line)
        XCTAssertEqual(rooms.first?.id, id, "the first line is not wholly seen", file: file, line: line)
    }

    /// Of every picture with the list in it.
    func checkRooms(_ name: String, file: StaticString, line: UInt) throws {
        let rooms = try rooms
        for fault in rooms.faults { XCTFail("\(name): \(fault)", file: file, line: line) }
        for shown in rooms.lines {
            let least: CGFloat = RoomsShown.isRoom(shown.id) ? 60 : 44
            XCTAssertGreaterThanOrEqual(
                shown.frame.height, least - 0.5, "\(name): the height of \(shown.id)", file: file, line: line)
            XCTAssertFalse(shown.label.isEmpty, "\(name): \(shown.id) has no words", file: file, line: line)
        }
        // On a turned phone the search takes the bar away.
        guard bar != nil else { return }
        XCTAssertEqual(
            element("rooms.title").label, try roomsTitle(site), "\(name): the title", file: file, line: line)
    }

    /// In every pass that has them.
    private static let withNumbers = ["folded", "list-folded", "lost-02-back", "new-01-first"]

    /// The letter of one's own avatar in the bar can be read on its ground, as both are drawn there.
    func checkAccount(_ name: String, _ frame: CGRect, picture: Data, file: StaticString, line: UInt) throws {
        guard avatars?.looks[Mock.userName] != .png else { return }
        // Within the avatar, which is smaller than its button.
        let avatar = frame.insetBy(dx: frame.width / 2 - 12, dy: frame.height / 2 - 12)
        XCTAssertGreaterThanOrEqual(
            try Pixels(png: picture, width: window.width).contrast(in: avatar), 4.5,
            "\(name): the letter of one's own avatar is too pale", file: file, line: line)
    }

    /// The number of every line that shows one is in the picture, not only in the tree: its frame is mostly
    /// of another colour than the line's ground. Of the lines that end `above` a message in the picture.
    func checkBadges(_ name: String, picture: Data, above: CGFloat, file: StaticString, line: UInt) throws {
        let rooms = try rooms
        guard !hasSheet else { return }
        let window = window
        // The home indicator may lie over the last points, and the search field stands over them.
        let end = min(window.maxY - 40, free.maxY, above)
        let seen = rooms.lines.filter { $0.frame.minY >= rooms.top && $0.frame.maxY <= end }
        guard seen.contains(where: { $0.badge != nil }) else {
            XCTAssertFalse(Self.withNumbers.contains(name), "\(name): no number", file: file, line: line)
            return
        }
        let pixels = try Pixels(png: picture, width: window.width)
        for shown in seen {
            guard let badge = shown.badge else { continue }
            let ground = pixels.at(CGPoint(x: badge.midX, y: shown.frame.minY + 3))
            let part = pixels.part(of: badge, unlike: ground)
            XCTAssertGreaterThan(part, 0.5, "\(name): the number of \(shown.id) is not drawn", file: file, line: line)
        }
    }

    /// Folded sections with something unread show a number.
    func expectNumbers(of sections: [String], file: StaticString = #filePath, line: UInt = #line) throws {
        let lines = try rooms.lines
        for id in sections {
            XCTAssertNotNil(
                lines.first { $0.id == "section.\(id)" }?.badge, "no number of \(id)", file: file, line: line)
        }
    }

    // Moving in the list

    /// By most of what is seen; false at the end of the list. A drag that moves nothing is made again, once: now and
    /// then the simulator of a slow machine loses one, and `audit.txt` then has a line of it.
    func dragRooms(down: Bool) throws -> Bool {
        let before = try rooms.lines
        for isAgain in [false, true] {
            let free = free
            drag(by: free.height * (down ? -0.7 : 0.7), in: free)
            if try rooms.lines == before { continue }
            if isAgain { try note("the rooms", "lost drag", "the list has moved only with the second one") }
            return true
        }
        return false
    }

    /// Drags the list until the line is there and wholly seen, first down to the end, then up: a line that is
    /// far away is not built and does not exist. On iOS 26 the list ends with the last line's lower margin under the
    /// search field: that line counts when its middle, where a tap goes, is free.
    func reachRow(_ id: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        for down in [true, false] {
            for _ in 0..<150 {
                let row = element(id)
                if row.exists, reach(row) || isLastLine(row) { return }
                guard try dragRooms(down: down) else { break }
            }
        }
        XCTFail("\(id) is not in the list", file: file, line: line)
        throw Stuck(what: "no \(id)")
    }

    private func isLastLine(_ row: XCUIElement) -> Bool {
        guard row.exists, (try? rooms.lines.last?.id) == row.identifier else { return false }
        let (frame, free) = (row.frame, free)
        return frame.minY >= free.minY && frame.midY < free.maxY && row.isHittable
    }

    func tapRow(_ id: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await reachRow(id, file: file, line: line)
        element(id).tap()
    }

    func tapStatusBar() {
        // The clock: the middle of the bar is no part of the screen on most phones.
        app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: window.width * 0.17, dy: 30)).tap()
    }

    /// By a tap on the clock, until `first` is the first line. The system takes that tap, and the app's record of
    /// fingers has nothing of it: where the list has not moved at all there is another, once, with a line in
    /// `audit.txt`.
    func goToTop(_ first: String) async throws {
        let before = try rooms.lines
        tapStatusBar()
        // It scrolls a little too far first.
        func isThere() -> Bool { (try? rooms)?.first?.id == first }
        if try await wait(10, isThere) { return }
        if try rooms.lines == before {
            try note("the clock", "lost tap", "the list has not moved")
            tapStatusBar()
        }
        try await need("the clock does not lead to the top", isThere)
    }

    /// From the top to the end, with a picture of each step; gives every line once, in the list's order. The
    /// audit goes the way again by itself: it changes the text size, and near the end the list moves with it.
    func shootWholeList(_ name: String) async throws -> [RoomsShown.Line] {
        var all: [RoomsShown.Line] = []
        for number in 1...40 {
            for line in try rooms.lines where !all.contains(where: { $0.id == line.id }) { all.append(line) }
            try await shoot(String(format: "\(name)-%02d", number), audited: true)
            if try dragRooms(down: true) { continue }
            try await auditWholeList(name, from: all.first?.id ?? "", steps: number)
            return all
        }
        throw Stuck(what: "the list has no end")
    }

    private func auditWholeList(_ name: String, from first: String, steps: Int) async throws {
        for number in 1...steps {
            try await goToTop(first)
            for _ in 1..<number { _ = try dragRooms(down: true) }
            try auditAlone(String(format: "\(name)-%02d", number))
        }
        try await goToTop(first)
    }

    /// All rows of the scene `rooms`, in their order, each read as its table says.
    func expectSceneRooms(
        _ lines: [RoomsShown.Line], file: StaticString = #filePath, line: UInt = #line
    ) throws {
        XCTAssertEqual(
            lines.map(\.id), SceneRow.sections.flatMap { ["section.\($0.id)"] + $0.rows.map { "room.\($0.id)" } },
            "the order of the list", file: file, line: line)
        for (id, title, rows) in SceneRow.sections {
            let header = lines.first { $0.id == "section.\(id)" }
            XCTAssertEqual(header?.label, try words(title), file: file, line: line)
            XCTAssertEqual(header?.value, try words("mobile.rooms.expanded"), id, file: file, line: line)
            for row in rows {
                let shown = lines.first { $0.id == "room.\(row.id)" }
                let spoken = try spoken(row)
                XCTAssertEqual(shown?.label, spoken.label, file: file, line: line)
                XCTAssertEqual(shown?.value, spoken.value, row.id, file: file, line: line)
            }
        }
    }

    /// Taps a header and waits until it says that its section is folded, or open again.
    func toggle(_ section: String, folded: Bool) async throws {
        let id = "section.\(section)"
        try await tapRow(id)
        let state = try words(folded ? "mobile.rooms.collapsed" : "mobile.rooms.expanded")
        try await need("\(id) does not change") { (element(id).value as? String)?.hasPrefix(state) == true }
    }

    /// The whole height of a button in the bar takes a tap, not only its middle: each tap lets `isOpen` hold,
    /// and `close` ends it.
    func expectTakesTaps(
        _ id: String, isOpen: () -> Bool, close: () async throws -> Void, file: StaticString = #filePath,
        line: UInt = #line
    ) async throws {
        for distance in [0.0, -20, 20] {
            let frame = button(id).frame
            app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: frame.midX, dy: frame.midY + distance)).tap()
            let opens = try await wait(5, isOpen)
            XCTAssertTrue(opens, "\(id): a tap \(distance) points from the middle", file: file, line: line)
            if opens { try await close() }
        }
    }

    func expectMenuButtonTakesTaps(file: StaticString = #filePath, line: UInt = #line) async throws {
        let last = try item("rail.add_server")
        try await expectTakesTaps(
            "workspaces.menu", isOpen: { last.exists },
            close: {
                app.windows.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.9)).tap()
                try await needNoMenu()
            }, file: file, line: line)
    }

    // The server and the background

    func needSockets(
        _ server: Mock.Server, live: Int, within timeout: TimeInterval = 40
    ) async throws {
        let end = Date().addingTimeInterval(timeout)
        while try await mock.sockets(server).live != live {
            if Date() >= end { try await need("not \(live) live connections", timeout: 0) { false } }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
    }

    /// The connection ends and none comes in its place.
    func loseServer(_ server: Mock.Server) async throws {
        try await mock.refuse(server, true)
        try await mock.kill(server)
    }

    /// The server comes back while much of a pause is left, and "Retry now" does not wait for its end: without
    /// the tap the app would come back by itself only then. A slow machine may need half of a pause once.
    func retryNow(_ server: Mock.Server, file: StaticString = #filePath, line: UInt = #line) async throws {
        for attempt in 1...2 {
            try await reachStripRetry()
            let pause = try await needCountdown(atLeast: 10)
            let seen = Date()
            try await mock.refuse(server, false)
            button("strip.retry").tap()
            try await needSockets(server, live: 1)
            // The strip rounds up, and it was read a moment ago: near the pause's end nothing is proven.
            let isInTime = Date().timeIntervalSince(seen) < Double(pause) / 2
            try await needLiveRooms()
            if isInTime { return }
            if attempt == 1 { try await loseServer(server) }
        }
        XCTFail("\"Retry now\" waited for the end of the pause", file: file, line: line)
    }

    private func reachStripRetry() async throws {
        try await need(button("strip.retry"), "strip.retry")
        XCTAssertTrue(reach(button("strip.retry")), "strip.retry cannot be reached by scrolling")
        XCTAssertEqual(button("strip.retry").label, try words("connection.retry"))
    }

    /// To the home screen; the session ends.
    func leaveApp(_ server: Mock.Server) async throws {
        XCUIDevice.shared.press(.home)
        try await need("the app does not go to the background") { app.state != .runningForeground }
        try await needSockets(server, live: 0)
    }

    /// To the home screen, and ended there once the app says that it has saved what it had to. Under a test
    /// iOS never suspends it.
    func endInBackground(_ server: Mock.Server) async throws {
        let done = XCTDarwinNotificationExpectation(
            notificationName: "io.github.sokolcloud.rustket.ui.background-done")
        try await leaveApp(server)
        let result = await XCTWaiter().fulfillment(of: [done], timeout: 60)
        guard result == .completed else {
            try await need("the app does not say that it is done in the background", timeout: 0) { false }
            return
        }
        app.terminate()
    }
}
