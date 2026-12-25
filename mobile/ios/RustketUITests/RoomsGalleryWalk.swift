import XCTest

/// Passes 9 and 10: every state of the rooms in another language, look and text size; pass 10 also turns the
/// phone.
final class RoomsGalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// The rooms from the top to the end, a room's page, "My account".
    @MainActor
    func testList() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try walk.expectTop("section.favorites")
        walk.avatars = ServerAvatars(server: server)
        try walk.expectSceneRooms(try await walk.shootWholeList("list"))
        // Its name is long, and it has a kind of its own.
        try await walk.tapRow("room.demo-thread-panel")
        try await walk.need(walk.element("room.title"), "room.title")
        try await walk.need(walk.element("timeline"), "timeline")
        try await walk.shoot("room")
        try await walk.goBack()
        try await walk.openAccount()
        try await walk.needOnline()
        try await walk.shoot("account", to: walk.button("home.remove"))
        try await walk.goBack()
        // Only two threads of the room are unread, and those stay so.
        try await walk.expectOnlyRead(server, [])

        guard walk.pass.hasPrefix("10") else { return }
        try await walk.turn()
        walk.tapStatusBar()
        try await walk.reachRow("section.favorites")
        try await walk.shoot("list-landscape")
    }

    /// Every section folded: those with something unread say how much.
    @MainActor
    func testFolded() async throws {
        let walk = try Walk(self)
        _ = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        for section in SceneRow.sections { try await walk.toggle(section.id, folded: true) }
        let collapsed = try walk.words("mobile.rooms.collapsed")
        let unread = try walk.beginning("sidebar.unread_collapsed")
        for section in SceneRow.sections {
            try await walk.reachRow("section.\(section.id)")
            let value = walk.element("section.\(section.id)").value as? String
            if section.rows.contains(where: { $0.unread > 0 }) {
                XCTAssertTrue(value?.hasPrefix("\(collapsed), \(unread)") == true, "\(section.id) says nothing unread")
            } else {
                XCTAssertEqual(value, collapsed, section.id)
            }
        }
        XCTAssertFalse(try walk.rooms.lines.contains { RoomsShown.isRoom($0.id) }, "a room of a folded section")
        try walk.expectNumbers(
            of: SceneRow.sections.filter { $0.rows.contains { $0.unread > 0 } }.map(\.id))
        try await walk.reachRow("section.favorites")
        try await walk.shoot("folded", to: walk.element("section.direct_messages"))
    }

    /// The strip's forms: no way to the server, connecting over saved rooms, a load that failed.
    @MainActor
    func testStrip() async throws {
        let walk = try Walk(self)
        let state = Walk.freshState()
        let server = try await walk.enterRooms("rooms", state: state)
        try await walk.needLiveRooms()
        try await walk.endInBackground(server)

        try await walk.mock.refuse(server, true)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        // From the second try on the reason stands there; a pause this long comes at the third or later.
        try await walk.needCountdown(atLeast: 6)
        try walk.expectSaved(1, updating: false)
        XCTAssertTrue(
            walk.strip.first?.hasPrefix(try walk.beginning("connection.reconnecting_reason")) == true,
            "no reason in the strip")
        try await walk.shoot("strip-01-lost", from: walk.element("strip.0"), to: walk.element("strip.1"), still: false)
        if walk.pass.hasPrefix("10") {
            try await walk.turn()
            try await walk.needCountdown(atLeast: 6)
            try await walk.shoot(
                "strip-02-lost-landscape", from: walk.element("strip.0"), to: walk.element("strip.1"), still: false)
            try await walk.turn(to: .portrait)
        }

        try await walk.mock.refuse(server, false)
        try await walk.mock.answer(server, on: .rooms, how: .hold)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.need(walk.element("strip.0"), "strip.0")
        try walk.expectSaved(0, updating: true)
        try await walk.shoot("strip-03-updating", from: walk.element("strip.0"), still: false)

        try await walk.mock.answer(server, on: .rooms, how: .cut)
        let failed = try walk.beginning("mobile.sync.failed")
        try await walk.needCountdown(atLeast: 6)
        XCTAssertTrue(walk.strip.contains { $0.hasPrefix(failed) }, "nothing about the load that failed")
        XCTAssertFalse(walk.button("strip.retry").exists, "\"Retry now\" for a load that is tried again by itself")
        try await walk.shoot("strip-04-failed", from: walk.element("strip.0"), still: false)
    }

    /// A first load, and a workspace without rooms.
    @MainActor
    func testLoading() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState(), rooms: .hold)
        try await walk.need(walk.element("rooms.loading"), "rooms.loading")
        try await walk.shoot("loading", from: walk.element("rooms.loading"), audited: true, still: false)
        XCTAssertTrue(walk.element("rooms.loading").exists && !walk.hasStrip, "the picture shows another state")
        try await walk.mock.answer(server, on: .rooms, how: .ok)

        // The app gives a load up after 60 seconds, and the audit may take as long: one for it alone, however it
        // ends.
        _ = try await walk.enterRooms("rooms", state: Walk.freshState(), rooms: .hold)
        try await walk.need(walk.element("rooms.loading"), "rooms.loading")
        try walk.auditAlone("loading")
    }

    /// The keychain's sentence stands first, above rooms and without them.
    @MainActor
    func testKeychain() async throws {
        let walk = try Walk(self)
        walk.inMemory = true
        _ = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try await expectSecrets(walk)
        try await walk.shoot("keychain-01-rooms")
    }

    @MainActor
    func testEmpty() async throws {
        let walk = try Walk(self)
        walk.site = Mock.emptyName
        let state = Walk.freshState()
        _ = try await walk.enterRooms("empty", state: state)
        try await walk.need(walk.element("rooms.empty"), "rooms.empty")
        try await walk.shoot("empty")
        walk.inMemory = true
        walk.launch(state: state)
        try await walk.need(walk.element("rooms.empty"), "rooms.empty")
        try await expectSecrets(walk)
        try await walk.shoot("keychain-02-empty", to: walk.element("rooms.empty"))
    }

    @MainActor
    private func expectSecrets(_ walk: Walk) async throws {
        let sentence = walk.element("rooms.secrets")
        try await walk.need(sentence, "rooms.secrets")
        XCTAssertTrue(walk.isShown(sentence), "the sentence is not at the top")
        if let first = try walk.rooms.lines.first {
            XCTAssertLessThanOrEqual(sentence.frame.maxY, first.frame.minY + 1, "the sentence is not above the rooms")
        }
    }

    /// Hundreds of rooms, one with a name of 300 letters.
    @MainActor
    func testManyRooms() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("many-rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        walk.avatars = ServerAvatars(server: server)
        try walk.expectTop("section.channels")
        try await walk.shoot("many-01-top")
        try await walk.reachRow("room.demo-room-030")
        try await walk.shoot("many-02-long-name")
    }

    override func tearDown() { Walk.end() }
}
