import XCTest

/// Of passes 9 and 10: the search and the display's sheet.
extension RoomsGalleryWalk {
    @MainActor
    private func enter() async throws -> Walk {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        walk.avatars = ServerAvatars(server: server)
        return walk
    }

    /// With the keyboard and without, with a match and without one; pass 10 also turns the phone.
    @MainActor
    func testFind() async throws {
        let walk = try await enter()
        try await walk.openSearch()
        try await walk.shoot("find-01-open")
        try await walk.search("le")
        try await walk.need("no room is found") { (try? walk.rooms)?.lines.first?.id == "section.teams" }
        try await walk.shoot("find-02-match")
        if walk.pass.hasPrefix("10") {
            try await walk.turn()
            try await walk.shoot("find-03-match-landscape")
            XCUIDevice.shared.orientation = .portrait
            try await walk.need("the window does not turn back") { walk.window.width < walk.window.height }
        }
        try await walk.search("zz")
        try await walk.need(walk.element("rooms.none"), "rooms.none")
        XCTAssertEqual(walk.element("rooms.none").label, try walk.words("mobile.rooms.none_match"))
        try await walk.shoot("find-04-none", from: walk.element("rooms.none"))
        // Higher than the room over the keyboard at the largest text, the sentence scrolls to its end.
        let sentence = walk.element("rooms.none")
        for _ in 0..<5 where sentence.frame.maxY > walk.free.maxY {
            let free = walk.free
            walk.drag(by: free.height * -0.4, in: free)
        }
        XCTAssertLessThanOrEqual(sentence.frame.maxY, walk.free.maxY, "the end of the sentence stays covered")
        // The keyboard's own button puts it away, and the search goes on.
        walk.searchField.typeText("\n")
        try await walk.need("the keyboard stays") { walk.keyboard == nil }
        XCTAssertTrue(walk.element("rooms.none").exists, "the search ends with the keyboard")
        try await walk.shoot("find-05-none-no-keyboard")
        try await walk.cancelSearch()
        try walk.expectTop("section.favorites")
    }

    /// The sheet from its top to its end.
    @MainActor
    func testDisplay() async throws {
        let walk = try await enter()
        try await walk.openDisplay()
        walk.expectLanguage("display.close")
        try await walk.shoot("display")
        try await walk.reachChoice(walk.button("display.usernames"), "display.usernames")
        try await walk.shoot("display-end")
        try await walk.closeDisplay()
        try walk.expectTop("section.favorites")
    }
}
