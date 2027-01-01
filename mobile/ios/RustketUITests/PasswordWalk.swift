import XCTest

/// Pass 43: the password that this phone made for the keys: the banner, its page, a copy, the home screen, "I saved my
/// password", the question before leaving, and a screen that is recorded.
final class PasswordWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    @MainActor
    func testShownAndSaved() async throws {
        let (walk, server) = try await Walk.withNewPassword(self)
        try await walk.shoot("rooms-01-waits")
        try await walk.openSaving(by: "rooms.keys.act")
        let words = walk.savedWords
        XCTAssertEqual(words.split(separator: " ").count, 12, "not twelve words")
        try await walk.shoot("page-01", to: walk.button("save.later"))
        let picture = walk.picture()
        let (place, title) = try await walk.placesInSaving()
        let shown = try XCTUnwrap(Kept(picture, points: walk.window.width))
        XCTAssertGreaterThan(shown.ink(in: place), 0.02, "no words in the walk's own picture")

        // What iOS keeps of the app for its switcher.
        let before = try PhoneFiles.kept()
        try await walk.leaveApp(server)
        var kept: [Data] = []
        try await walk.need("iOS has kept no picture") {
            kept = ((try? PhoneFiles.kept(but: before)) ?? [])
            return kept.count > 1
        }
        try walk.note("kept", "\(kept.count) pictures")
        for (number, data) in kept.enumerated() {
            let one = try XCTUnwrap(Kept(data, points: walk.window.width), "kept picture \(number) cannot be read")
            try one.png?.write(to: walk.folder.appendingPathComponent("kept-\(number + 1).png"))
            XCTAssertGreaterThan(one.ink(in: title), 0.02, "kept picture \(number + 1) is not of the page")
            XCTAssertEqual(one.ink(in: place), 0, accuracy: 0.0005, "the words are in kept picture \(number + 1)")
        }
        walk.app.activate()
        try await walk.needWords()
        XCTAssertTrue(walk.savedWords == words, "other words after the home screen")
        try await walk.shoot("page-02-back")

        try await walk.inSaving("save.later")
        try await walk.needNoSaving()
        try await walk.needKeysBanner("e2e.banner_save_password")
        XCTAssertFalse(walk.button("rooms.keys.later").exists, "it can be put off for good")

        try await walk.openAccount()
        try await walk.reachKeys("mobile.e2e.state_to_save")
        try await walk.shoot("account-01-waits")
        try await walk.openSaving(by: "home.keys.act")
        try await walk.inSaving("save.copy")
        try await walk.need(walk.element("save.copied"), "save.copied")
        try await walk.shoot("page-03-copied")
        try await walk.inSaving("save.done")
        try await walk.needAlert("e2e.save_password_title")
        try await walk.shoot("page-04-question")
        try await walk.answer("e2e.cancel")
        try await walk.needNoAlert()
        try await walk.inSaving("save.done")
        try await walk.needAlert("e2e.save_password_title")
        try await walk.answer("e2e.i_saved")
        try await walk.needNoSaving()
        try await walk.expectMessage("e2e.enabled_toast")
        try await walk.reachKeys("e2e.account_state_ready")
        try await walk.shoot("account-02-saved")
        try await walk.needMessageToGo()

        // Nothing is lost by leaving now, and the next sign-in asks for what was copied.
        try await walk.tap("home.signOut")
        try await walk.need(walk.element("login.password"), "login.password")
        try await walk.signIn()
        try await walk.needRoomsTitle()
        try await walk.refuseSaving(within: 5)
        try await walk.needKeysBanner("e2e.banner_enter_password")
        try await walk.openUnlock(by: walk.button("rooms.keys.act"), "rooms.keys.act")
        try await walk.pasteSecret()
        try await walk.need("the paste is another text", timeout: 10) { walk.secretLength == words.count }
        try await walk.sendSecret()
        try await walk.needUnlocked()
        try await walk.needNoKeysBanner()
        try await walk.expectNothingPlain(server)
    }

    /// Both ways out name the password, and lead to it instead.
    @MainActor
    func testBeforeLeaving() async throws {
        let (walk, server) = try await Walk.withNewPassword(self)
        try await walk.openAccount()
        for (name, id, body) in [
            ("leave-01-sign-out", "home.signOut", "e2e.sign_out_warning_body"),
            ("leave-02-remove", "home.remove", "e2e.remove_warning_body"),
        ] {
            try await walk.tap(id)
            try await walk.needAlert("e2e.sign_out_warning_title")
            try walk.expectAlert(says: [try walk.words(body), try walk.words("e2e.sign_out_warning_hint")])
            try await walk.shoot(name)
            try await walk.answer("e2e.banner_save_password_action")
            try await walk.needWords()
            try await walk.inSaving("save.close")
            try await walk.needNoSaving()
            XCTAssertFalse(walk.app.alerts.firstMatch.exists, "the question comes back by itself")
            try await walk.need(walk.element("home.user"), "home.user")
        }
        try await walk.goBack()
        try await walk.needKeysBanner("e2e.banner_save_password")
        try await walk.expectNothingPlain(server)
    }

    /// A recorded screen has no words, and neither does VoiceOver.
    @MainActor
    func testRecorded() async throws {
        let walk = try Walk(self)
        walk.isCaptured = true
        _ = try await walk.enterNewPassword()
        try await walk.touch(walk.button("rooms.keys.act"), "rooms.keys.act")
        try await walk.need(walk.element("save.words.hidden"), "save.words.hidden")
        try await walk.restingFrame(of: walk.button("save.close"), "save.close")
        XCTAssertEqual(walk.element("save.words.hidden").label, try walk.words("mobile.e2e.hidden_while_recorded"))
        XCTAssertFalse(walk.element("save.words").exists, "the words are in a recording")
        XCTAssertFalse(walk.button("save.done").isEnabled, "nobody has seen what is to be saved")
        try await walk.shoot("recorded")
    }

    /// The phone cannot keep the keys.
    @MainActor
    func testInMemory() async throws {
        let walk = try Walk(self)
        walk.inMemory = true
        _ = try await walk.enterNewPassword()
        try await walk.openSaving(by: "rooms.keys.act")
        XCTAssertLessThan(walk.element("save.memory").frame.maxY, walk.element("save.words").frame.minY)
        XCTAssertTrue(walk.element("save.memory.goes").exists)
        try await walk.shoot("memory")
    }
}

extension Walk {
    static func withNewPassword(_ test: XCTestCase) async throws -> (Walk, Mock.Server) {
        let walk = try Walk(test)
        return (walk, try await walk.enterNewPassword())
    }

    /// Signed in for the first time, and the banner says that the password waits.
    func enterNewPassword() async throws -> Mock.Server {
        let server = try await enterReading("keys-new")
        try await needKeysBanner("e2e.banner_save_password")
        return server
    }

    /// Made for this run by the app and known to the mock's server alone; still no failure names them.
    var savedWords: String { element("save.words").label }

    func needWords() async throws {
        try await need(element("save.words"), "save.words")
        try await restingFrame(of: button("save.close"), "save.close")
    }

    func openSaving(by id: String) async throws {
        try await touch(button(id), id)
        try await needWords()
    }

    func needNoSaving() async throws {
        try await need("the page with the password stays") {
            !button("save.close").exists && !element("save.words").exists
        }
    }

    /// A button of the page, in sight and by one tap.
    func inSaving(_ id: String) async throws {
        let button = button(id)
        try await need("\(id) is off") { button.exists && button.isEnabled }
        if id != "save.close" { try await reachInUnlock(button, id) }
        try await touch(button, id)
    }

    /// Where the words and the title stand on the page, in points.
    func placesInSaving() async throws -> (words: CGRect, title: CGRect) {
        try await reachInUnlock(element("save.words"), "save.words")
        let title = app.staticTexts[try words("e2e.save_password_title")].firstMatch
        try await need(title, "the page's title")
        return (element("save.words").frame, title.frame)
    }
}

/// A picture of the screen, also one that iOS keeps of the app, smaller or not.
struct Kept {
    private let image: CGImage
    private let scale: CGFloat

    init?(_ data: Data, points: CGFloat) {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
            let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else { return nil }
        (self.image, scale) = (image, CGFloat(image.width) / points)
    }

    var png: Data? { UIImage(cgImage: image).pngData() }

    /// How much of this place, in points, is not of its ground's colour: letters. The ground is what most of it has.
    func ink(in place: CGRect) -> Double {
        let pixels = CGRect(
            x: place.minX * scale, y: place.minY * scale, width: place.width * scale, height: place.height * scale
        ).integral
        guard let part = image.cropping(to: pixels), let space = CGColorSpace(name: CGColorSpace.sRGB) else { return 1 }
        var bytes = [UInt8](repeating: 0, count: part.width * part.height * 4)
        let isDrawn = bytes.withUnsafeMutableBytes { buffer in
            let context = CGContext(
                data: buffer.baseAddress, width: part.width, height: part.height, bitsPerComponent: 8,
                bytesPerRow: part.width * 4, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            context?.draw(part, in: CGRect(x: 0, y: 0, width: part.width, height: part.height))
            return context != nil
        }
        guard isDrawn else { return 1 }
        let greys: [Int] = stride(from: 0, to: bytes.count, by: 4).map { (first: Int) -> Int in
            let (red, green, blue) = (Int(bytes[first]), Int(bytes[first + 1]), Int(bytes[first + 2]))
            return (red + green + blue) / 3
        }
        var counts = [Int](repeating: 0, count: 256)
        for grey in greys { counts[grey] += 1 }
        let ground = counts.indices.max { counts[$0] < counts[$1] } ?? 0
        let inked: Int = greys.count { abs($0 - ground) > 40 }
        return Double(inked) / Double(max(greys.count, 1))
    }
}
