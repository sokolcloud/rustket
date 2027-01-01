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

    /// The password that this phone made, upright and turned, to its last button.
    @MainActor
    private func saving(_ walk: Walk, _ name: String) async throws {
        try await both(walk, "rooms.title") { turned in
            try await walk.shoot("\(name)-01-rooms\(turned)", to: walk.button("rooms.keys.act"))
        }
        XCTAssertTrue(walk.reach(walk.button("rooms.keys.act")), "the banner's button cannot be reached")
        try await walk.openSaving(by: "rooms.keys.act")
        try await both(walk, "save.close") { turned in
            try await walk.shoot("\(name)-02-page\(turned)")
            try await shootRest(walk, name, turned)
        }
    }

    @MainActor
    private func shootRest(_ walk: Walk, _ name: String, _ turned: String = "") async throws {
        for (number, id) in ["save.words", "save.later"].enumerated() {
            try await walk.reachInUnlock(walk.element(id), id)
            try await walk.shoot("\(name)-0\(number + 3)-\(id.dropFirst(5))\(turned)")
        }
    }

    @MainActor
    func testTheNewPassword() async throws {
        let (walk, server) = try await Walk.withNewPassword(self)
        try await saving(walk, "save")
        try await walk.inSaving("save.copy")
        try await walk.need(walk.element("save.copied"), "save.copied")
        try await walk.shoot("save-06-copied")
        try await walk.inSaving("save.done")
        try await walk.needAlert("e2e.save_password_title")
        try await walk.shoot("save-07-question")
        try await walk.answer("e2e.cancel")
        try await walk.needNoAlert()
        try await walk.inSaving("save.later")
        try await walk.needNoSaving()

        try await walk.openAccount()
        try await walk.reachKeys("mobile.e2e.state_to_save")
        try await walk.shoot("save-08-account")
        try await walk.tap("home.signOut")
        try await walk.needAlert("e2e.sign_out_warning_title")
        try await walk.shoot("save-09-sign-out")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
        try await walk.goBack()
        try await walk.expectNothingPlain(server)
    }

    /// "I saved my password", and once more at the same place a moment later: the yes of its question lies there, in
    /// English, and takes no such tap.
    @MainActor
    func testTwoTapsAreNoYes() async throws {
        let walk = try Walk(self, language: "en")
        _ = try await walk.enterNewPassword()
        XCTAssertTrue(walk.reach(walk.button("rooms.keys.act")), "the banner's button cannot be reached")
        try await walk.openSaving(by: "rooms.keys.act")
        for id in ["save.words", "save.later", "save.done"] { try await walk.reachInUnlock(walk.element(id), id) }
        let button = walk.button("save.done")
        try await walk.need("save.done is off") { button.isEnabled }
        let frame = button.frame
        let place = walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: frame.midX, dy: frame.midY))
        place.tap()
        place.tap()
        try await walk.needAlert("e2e.save_password_title")
        let yes = walk.app.alerts.buttons[try walk.words("e2e.i_saved")].firstMatch
        try await walk.need("the yes never works") { yes.isEnabled }
        XCTAssertTrue(yes.frame.contains(CGPoint(x: frame.midX, y: frame.midY)), "the yes is not where the taps were")
        XCTAssertTrue(walk.button("save.close").exists, "the page went with the second tap")
        try await walk.shoot("save-en-07-question")
        try await walk.answer("e2e.cancel")
        try await walk.needNoAlert()
        try await walk.needWords()
    }

    /// "Sign out", and once more at the same place a moment later: at this size "Sign out anyway" lies there. Nobody is
    /// signed out by a question that nobody can have read, and the password stays.
    @MainActor
    func testTwoTapsSignNobodyOut() async throws {
        let (walk, server) = try await Walk.withNewPassword(self)
        try await walk.openAccount()
        try await walk.tap("home.signOut")
        try await walk.needAlert("e2e.sign_out_warning_title")
        let yes = walk.app.alerts.buttons[try walk.words("e2e.sign_out_anyway")].firstMatch
        try await walk.need(yes, "the yes")
        let over = yes.frame
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
        let both = walk.button("home.signOut").frame.intersection(over)
        XCTAssertFalse(both.isEmpty, "the yes is not where the button is")
        let place = walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: both.midX, dy: both.midY))
        place.tap()
        place.tap()
        try await Task.sleep(for: .seconds(2))
        XCTAssertFalse(walk.app.alerts.firstMatch.exists, "the second tap came too late to answer")
        XCTAssertTrue(walk.button("home.signOut").exists, "signed out by the second tap")
        try await walk.shoot("save-10-not-signed-out")
        try await walk.goBack()
        try await walk.need(walk.button("rooms.keys.act"), "the password is gone")
        try await walk.expectNothingPlain(server)
    }

    /// Thai has the tallest lines.
    @MainActor
    func testTheNewPasswordInThai() async throws {
        let walk = try Walk(self, language: "th")
        _ = try await walk.enterNewPassword()
        XCTAssertTrue(walk.reach(walk.button("rooms.keys.act")), "the banner's button cannot be reached")
        try await walk.openSaving(by: "rooms.keys.act")
        try await walk.shoot("save-th-02-page")
        try await shootRest(walk, "save-th")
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
