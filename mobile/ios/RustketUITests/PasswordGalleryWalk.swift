import XCTest

/// Pass 45: the password that this phone made, at the largest text, in the language with the longest words, in the dark,
/// and on a turned phone; in Thai and in English too.
final class PasswordGalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// The page, upright and turned, to its last button.
    @MainActor
    private func saving(_ walk: Walk, _ name: String) async throws {
        try await walk.both("rooms.title") { turned in
            try await walk.shoot("\(name)-01-rooms\(turned)", to: walk.button("rooms.keys.act"))
        }
        XCTAssertTrue(walk.reach(walk.button("rooms.keys.act")), "the banner's button cannot be reached")
        try await walk.openSaving(by: "rooms.keys.act")
        try await walk.both("save.close") { turned in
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
        let over = yes.frame.intersection(walk.app.alerts.firstMatch.frame)
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
        // Where the button stands depends on how far the list has run on after the finger.
        let button = walk.button("home.signOut")
        for _ in 0..<5 where button.frame.intersection(over).height < 40 {
            walk.drag(by: over.midY - button.frame.midY, in: walk.free, velocity: .slow)
        }
        let both = button.frame.intersection(over)
        XCTAssertGreaterThanOrEqual(both.height, 40, "the yes is not where the button is")
        let place = walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: both.midX, dy: both.midY))
        // One event: the second is as quick as a person's. It comes before the question, or is no answer to it.
        place.doubleTap()
        try await closeQuestion(walk)
        XCTAssertTrue(button.exists, "signed out by the second of two quick taps")
        // Each waits for the app to rest: the second lies on the question.
        let began = Date()
        place.tap()
        place.tap()
        let apart = Date().timeIntervalSince(began)
        try await closeQuestion(walk)
        if !button.exists {
            // At most so far apart. Whoever waits for that long has seen the question.
            guard apart > 0.8 else { throw walk.stuck("signed out by the second tap") }
            return try walk.note("home.signOut", "too slow", "the second tap came up to \(Int(apart * 1000)) ms later")
        }
        try await walk.shoot("save-10-not-signed-out")
        try await walk.goBack()
        try await walk.need(walk.button("rooms.keys.act"), "the password is gone")
        try await walk.expectNothingPlain(server)
    }

    /// The question may have come and gone, or still come.
    @MainActor
    private func closeQuestion(_ walk: Walk) async throws {
        guard try await walk.wait(5, { walk.app.alerts.firstMatch.exists }) else { return }
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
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
