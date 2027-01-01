import XCTest

/// Pass 44: all that is said of the keys at the largest text, in the language with the longest words, in the dark, and
/// on a turned phone.
final class KeysGalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// Upright and turned, with `id` at rest.
    @MainActor
    private func both(_ walk: Walk, _ id: String, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await steps("")
        try await walk.turn()
        try await walk.restingFrame(of: walk.element(id), id)
        try await steps("-turned")
        try await walk.turn(to: .portrait)
        try await walk.restingFrame(of: walk.element(id), id)
    }

    @MainActor
    func testThePage() async throws {
        let (walk, server) = try await Walk.withLockedKeys(self)
        try await both(walk, "rooms.title") { turned in
            try await walk.shoot("rooms-01-asked\(turned)", to: walk.button("rooms.keys.act"))
        }
        XCTAssertTrue(walk.reach(walk.button("rooms.keys.act")), "the banner's button cannot be reached")
        try await walk.openUnlock(by: walk.button("rooms.keys.act"), "rooms.keys.act")
        try await both(walk, "unlock.later") { turned in
            try await walk.shoot("page-01\(turned)")
            try await walk.reachInUnlock(walk.button("unlock.send"), "unlock.send")
            try await walk.shoot("page-01-end\(turned)")
        }
        try await walk.typeSecret("2718281")
        try await walk.show(true)
        try await walk.shoot("page-02-shown")
        try await walk.sendSecret()
        try await walk.needWrong()
        try await both(walk, "unlock.later") { turned in
            try await walk.reachInUnlock(walk.element("unlock.said"), "unlock.said")
            try await walk.shoot("page-03-wrong\(turned)")
        }
        try await walk.reachInUnlock(walk.button("unlock.send"), "unlock.send")
        try await walk.shoot("page-03-wrong-end")
        try await walk.touch(walk.button("unlock.later"), "unlock.later")
        try await walk.needNoUnlock()

        try await walk.openAccount()
        try await walk.reachKeys("e2e.account_state_locked")
        try await both(walk, "home.keys") { turned in
            try await walk.reachKeys("e2e.account_state_locked")
            try await walk.shoot("account-01-locked\(turned)")
        }
        try await walk.goBack()
        try await walk.expectNothingPlain(server)
    }

    @MainActor
    func testTheRoom() async throws {
        let (walk, server) = try await Walk.withLockedKeys(self)
        try await walk.openRoom(Walk.party.rid, Walk.party.name)
        try await walk.needPageRest()
        try await walk.shoot("room-01-newest")
        try await walk.toEnd("timeline.unlock")
        try await walk.shoot("room-01-end")
        try await walk.turn()
        try await walk.needPageRest()
        try await walk.toEnd("timeline.unlock")
        try await walk.shoot("room-01-end-turned")
        try await walk.turn(to: .portrait)
        try await walk.needPageRest()
        walk.scroll(older: true)
        walk.scroll(older: true)
        try await walk.needPageRest()
        try await walk.shoot("room-02-locked")
        let row = try walk.rowInTheMiddle()
        try await walk.openUnlock(byRow: row)
        try await walk.typeSecret(Mock.keysPassword)
        try await walk.sendSecret()
        try await walk.needUnlocked()
        try await walk.needOpenRows()
        try await walk.shoot("room-03-open")
        try await walk.goBack()

        try await walk.openRoom(Walk.gifts.rid, Walk.gifts.name)
        try await walk.needPageRest()
        try await walk.toEnd("room.bottom")
        try await walk.shoot("room-04-waits")
        try await walk.goBack()
        try await walk.openAccount()
        try await walk.reachKeys("e2e.account_state_ready")
        try await walk.shoot("account-02-ready")
        try await walk.goBack()
        try await walk.expectNothingPlain(server)
    }

    @MainActor
    func testFailed() async throws {
        let walk = try Walk(self)
        walk.recordFrames()
        let server = try await walk.addWorkspace("keys", state: Walk.freshState())
        try await walk.mock.fetchKeys(server, how: .error)
        try await walk.signIn()
        try await walk.needRoomsTitle()
        try await walk.refuseSaving()
        try await walk.needKeysBanner("e2e.banner_error")
        try await both(walk, "rooms.title") { turned in
            try await walk.shoot("failed-01-rooms\(turned)", to: walk.button("rooms.keys.act"))
        }
        try await walk.openAccount()
        try await walk.reachKeys("e2e.account_state_error")
        try await walk.shoot("failed-02-account")
        try await walk.goBack()
        try await walk.expectNothingPlain(server)
    }
}

extension Walk {
    /// Down to this part of the list's end, where it stands at the largest text.
    fileprivate func toEnd(_ id: String) async throws {
        for _ in 0..<12 {
            let part = element(id)
            if part.exists, part.isHittable, part.frame.maxY <= free.maxY + 1 { return }
            scroll(older: false)
            try await needPageRest()
        }
        throw stuck("\(id) at the end of the list cannot be reached")
    }
}
