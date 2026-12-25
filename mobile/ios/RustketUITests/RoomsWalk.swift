import XCTest

/// Pass 8: the rooms, one sequence per test, each from a fresh start on a server of its own.
final class RoomsWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// From the top to the end, every row as it is read; a section folded; a room's page and "My account",
    /// and back at the same place.
    @MainActor
    func testList() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try walk.expectTop("section.favorites")
        try walk.expectSceneRooms(try await walk.shootWholeList("list"))

        try await walk.toggle("channels", folded: true)
        XCTAssertFalse(walk.element("room.demo-design").exists, "a room of the folded section")
        let value = walk.element("section.channels").value as? String ?? ""
        let (unread, mention) = (
            try walk.beginning("sidebar.unread_collapsed"), try walk.words("mobile.room_mark.mention")
        )
        XCTAssertTrue(value.contains(unread) && value.hasSuffix(mention), "what is unread in it: \(value)")
        try walk.expectNumbers(of: ["channels"])
        try await walk.shoot("list-folded")
        try await walk.toggle("channels", folded: false)
        try await walk.reachRow("room.demo-design")

        let before = try walk.rooms.lines
        walk.element("room.demo-design").tap()
        try await walk.need(walk.element("room.title"), "room.title")
        XCTAssertEqual(walk.element("room.title").label, "design")
        XCTAssertEqual(walk.element("room.title").value as? String, try walk.words("create_room.kind_channel"))
        try await walk.need(walk.element("room.bottom"), "room.bottom")
        try await walk.need(walk.element("timeline"), "timeline")
        try await walk.shoot("list-room")
        try await walk.goBack()
        // The room was read there.
        try await walk.needMark("demo-design", false)
        let after = before.map { $0.id == "room.demo-design" ? $0.asRead : $0 }
        XCTAssertEqual(try walk.rooms.lines, after, "the list after a room's page")
        try await walk.openAccount()
        try await walk.needOnline()
        try await walk.shoot("list-account")
        try await walk.goBack()
        XCTAssertEqual(try walk.rooms.lines, after, "the list after \"My account\"")
        // Its one unread message stood on screen.
        try await walk.expectOnlyRead(server, ["demo-design"])
    }

    /// In the middle of 300 channels rooms go to the top from below and from above, and nothing on screen
    /// moves. What has come is seen by a visible row, which is read elsewhere and then removed.
    @MainActor
    func testStandsStill() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("many-rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        let seen = "room.demo-room-080"
        try await walk.reachRow(seen)
        let first = try XCTUnwrap(try walk.rooms.first)
        XCTAssertNotEqual(first.id, seen)
        XCTAssertNotEqual(walk.element(seen).value as? String ?? "", "", "nothing unread")

        try await walk.mock.message(
            server, in: "demo-room-280", from: "leo", "From below", at: "2026-12-21T11:58:00Z")
        try await walk.mock.read(server, "demo-room-080")
        try await walk.need("the list does not change") { (walk.element(seen).value as? String ?? "").isEmpty }
        XCTAssertEqual(
            walk.element(first.id).frame.minY, first.frame.minY, accuracy: 1, "a room from below moved the list")

        try await walk.mock.message(server, in: "demo-room-005", from: "leo", "From above", at: Walk.newest)
        // Above what is seen the list gets shorter.
        try await walk.mock.remove(server, "demo-room-003")
        try await walk.mock.remove(server, "demo-room-080")
        try await walk.need("the room is not removed") { !walk.element(seen).exists }
        XCTAssertEqual(
            walk.element(first.id).frame.minY, first.frame.minY, accuracy: 1, "a room from above moved the list")
        try await walk.shoot("still-01-middle")

        walk.tapStatusBar()
        // It scrolls a little too far first.
        try await walk.need("the clock does not lead to the top") {
            (try? walk.rooms)?.first?.id == "section.channels"
        }
        try walk.expectTop("section.channels")
        XCTAssertEqual(
            try walk.rooms.lines.prefix(4).map(\.id),
            ["section.channels", "room.demo-room-005", "room.demo-room-280", "room.demo-room-001"])
        try await walk.shoot("still-02-top")
        try await walk.expectNothingRead(server)
    }

    /// At the very top a room that becomes the first is seen; its number goes when it is read elsewhere.
    @MainActor
    func testNewAtTheTop() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try walk.expectTop("section.favorites")
        let sam = walk.element("room.demo-dm-sam")
        try await walk.mock.message(server, in: "demo-dm-sam", from: "sam", "Are you there?", at: Walk.newest)
        try await walk.need("no message in the row") { sam.exists && sam.label.hasSuffix("Are you there?") }
        XCTAssertEqual(sam.value as? String, try walk.words("sidebar.rc_unread", count: 1))
        try walk.expectTop("section.favorites")
        XCTAssertEqual(try walk.rooms.lines.dropFirst().first?.id, "room.demo-dm-sam", "not the first favourite")
        XCTAssertTrue(walk.isShown(sam), "the new first room is not seen")
        try await walk.shoot("new-01-first")

        try await walk.mock.read(server, "demo-dm-sam")
        try await walk.mock.presence(server, "sam", .busy)
        let busy = try walk.words("status_menu.busy")
        try await walk.need("the row does not follow") {
            (sam.value as? String ?? "").isEmpty && sam.label.hasPrefix(busy)
        }
        try await walk.expectNothingRead(server)
    }

    /// The home screen and back: the same process, no strip, and what came meanwhile.
    @MainActor
    func testBackground() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        let process = walk.process
        XCTAssertNotNil(process)
        try await walk.leaveApp(server)
        try await walk.mock.message(server, in: "demo-random", from: "leo", "While you were away", at: Walk.newest)
        let start = ContinuousClock.now
        walk.app.activate()
        let back = try walk.app.snapshot()
        // Two seconds after the return it may show.
        if start.duration(to: .now) < .seconds(2) {
            XCTAssertFalse(Self.holds("strip.0", back), "a strip right after the return")
        } else {
            try walk.note("background-01-back", "strip", "not checked: the return took 2 s")
        }
        XCTAssertFalse(Self.holds("rooms.loading", back), "the rooms are loaded anew")
        XCTAssertFalse(RoomsShown(back).lines.isEmpty, "an empty list after the return")
        XCTAssertEqual(walk.process, process, "the app started anew")

        try await walk.needSockets(server, live: 1)
        try await walk.needLiveRooms()
        try await walk.reachRow("room.demo-random")
        let row = walk.element("room.demo-random")
        try await walk.need("no message in the row") { row.label.hasSuffix("While you were away") }
        XCTAssertEqual(row.value as? String, try walk.words("mobile.room_mark.unread"))
        try await walk.shoot("background-01-back")
        try await walk.expectNothingRead(server)
    }

    /// The server goes away under the list: the strip says so, and "Retry now" does not wait.
    @MainActor
    func testLostNetwork() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 1)
        try walk.expectNoStatus()
        try walk.expectTop("section.favorites")
        try await walk.needCountdown(atLeast: 6)
        try await walk.shoot("lost-01-strip", still: false)
        try await returnToOldStates(walk, server)
        try await walk.retryNow(server)
        try walk.expectTop("section.favorites")
        try await walk.shoot("lost-02-back", audited: true)
        try await walk.expectNothingRead(server)
    }

    /// Home and back while the server is still away: until the strip shows again nothing tells the last states.
    @MainActor
    private func returnToOldStates(_ walk: Walk, _ server: Mock.Server) async throws {
        let unknown = try walk.words("account.title")
        var before = 0
        // With a server that refuses at once the strip comes back in less than a second.
        for _ in 1...5 where before == 0 {
            try await walk.leaveApp(server)
            walk.app.activate()
            try await walk.need("the strip does not come back") {
                guard let back = try? walk.app.snapshot() else { return false }
                XCTAssertEqual(Self.found("rooms.account", back)?.label, unknown, "a status that is not known")
                if Self.found("strip.0", back) != nil { return true }
                before += 1
                return false
            }
        }
        try walk.note("lost-01-strip", "return", "looked at \(before) times before the strip came")
    }

    /// Ended in the background, started without the server: the saved rooms, and that they are saved.
    @MainActor
    func testOfflineStart() async throws {
        let walk = try Walk(self)
        let state = Walk.freshState()
        let server = try await walk.enterRooms("rooms", state: state)
        try await walk.needLiveRooms()
        try await walk.endInBackground(server)
        try await walk.mock.refuse(server, true)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.needCountdown(atLeast: 6)
        try walk.expectSaved(1, updating: false)
        try walk.expectNoStatus()
        try walk.expectTop("section.favorites")
        XCTAssertFalse(walk.element("rooms.loading").exists, "a ring over the saved rooms")
        try await walk.shoot("offline-01-saved", still: false)
        try await walk.retryNow(server)
        try await walk.expectNothingRead(server)
    }

    /// The first load is held: a ring, and never "No conversations yet".
    @MainActor
    func testFirstLoad() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState(), rooms: .hold)
        try await walk.need(walk.element("rooms.loading"), "rooms.loading")
        XCTAssertEqual(walk.element("rooms.loading").label, try walk.words("app.loading_rooms"))
        let isEmpty = try await walk.wait(3) { walk.element("rooms.empty").exists }
        XCTAssertFalse(isEmpty, "\"No conversations yet\" before the rooms were loaded")
        // The app gives the load up after 60 seconds, and the audit may take as long: passes 9 and 10 have it.
        try await walk.shoot("first-01-loading", audited: true, still: false)
        try await walk.mock.answer(server, on: .rooms, how: .ok)
        try await walk.needLiveRooms()
        try walk.expectTop("section.favorites")
        XCTAssertFalse(walk.element("rooms.loading").exists, "the ring stays")
        try await walk.expectNothingRead(server)
    }

    /// A restart whose load is held: the saved rooms and that they are being updated, no ring.
    @MainActor
    func testHeldAfterRestart() async throws {
        let walk = try Walk(self)
        let state = Walk.freshState()
        let server = try await walk.enterRooms("rooms", state: state)
        try await walk.needLiveRooms()
        try await walk.endInBackground(server)
        try await walk.mock.answer(server, on: .rooms, how: .hold)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.need(walk.element("strip.0"), "strip.0")
        try walk.expectSaved(0, updating: true)
        try walk.expectTop("section.favorites")
        XCTAssertFalse(walk.element("rooms.loading").exists, "a ring over the saved rooms")
        XCTAssertFalse(walk.button("strip.retry").exists, "\"Retry now\" while the app connects")
        try walk.expectNoStatus()
        try await walk.shoot("held-01-updating", audited: true)
        try await walk.mock.answer(server, on: .rooms, how: .ok)
        try await walk.needLiveRooms()
        try walk.expectTop("section.favorites")
        try await walk.expectNothingRead(server)
    }

    @MainActor
    func testEmpty() async throws {
        let walk = try Walk(self)
        walk.site = Mock.emptyName
        let server = try await walk.enterRooms("empty", state: Walk.freshState())
        try await walk.need(walk.element("rooms.empty"), "rooms.empty")
        XCTAssertEqual(walk.element("rooms.empty").label, try walk.words("sidebar.no_rooms"))
        XCTAssertFalse(walk.element("rooms.loading").exists, "the ring beside the sentence")
        try await walk.shoot("empty-01")
        try await walk.expectMenuButtonTakesTaps()
        try await walk.expectNothingRead(server)
    }

    private static func holds(_ id: String, _ element: any XCUIElementSnapshot) -> Bool { found(id, element) != nil }

    private static func found(_ id: String, _ element: any XCUIElementSnapshot) -> (any XCUIElementSnapshot)? {
        element.identifier == id ? element : element.children.lazy.compactMap { found(id, $0) }.first
    }

    override func tearDown() { Walk.end() }
}
