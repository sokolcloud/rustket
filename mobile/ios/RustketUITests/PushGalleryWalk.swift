import XCTest

/// Passes 24 and 25: every state of "Notifications" in "My account" in another language, look and text size. The
/// system's line for an encrypted message is not here: it follows the phone's language, not the app's.
final class PushGalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// "My account" of a new workspace whose server sends as `state` says; the system's question comes only `first`.
    @MainActor
    private func enter(
        _ walk: Walk, _ state: Mock.PushServer = .on, allow: Bool = true, first: Bool = true
    ) async throws -> Mock.Server {
        let server = try await walk.addWorkspace("sign-in")
        try await walk.mock.pushServer(server, state)
        try await walk.signIn()
        try await walk.needRoomsTitle()
        try await walk.refuseSaving()
        if first { try await walk.answerPushQuestion(allow: allow) }
        try await walk.openAccount()
        try await walk.needOnline()
        return server
    }

    /// On, then off by a tap, which takes the phone from the server, and on again.
    @MainActor
    func testSwitch() async throws {
        let walk = try Walk(self)
        _ = try await walk.beginPushes()
        let server = try await enter(walk)
        try await walk.needPushSection(on: true, "mobile.push.state_registered")
        try await walk.shootPushes("switch-01-on")
        try await walk.needPushRecords(server, 1)
        try await walk.touchPushSwitch()
        try await walk.needPushSection(on: false, "mobile.push.state_no_token")
        try await walk.needPushRecords(server, 0)
        try await walk.shootPushes("switch-02-off")
        try await walk.touchPushSwitch()
        try await walk.needPushSection(on: true, "mobile.push.state_registered")
        try await walk.needPushRecords(server, 1)
    }

    /// A server that sends none, one that sends them to the official apps alone, and one that does not say.
    @MainActor
    func testServers() async throws {
        let walk = try Walk(self)
        _ = try await walk.beginPushes()
        let states: [(String, Mock.PushServer, String)] = [
            ("server-01-off", .off, "mobile.push.state_server_off"),
            ("server-02-official", .official, "mobile.push.official_gateway"),
            ("server-03-unclear", .broken, "mobile.push.state_failed"),
        ]
        for (name, state, sentence) in states {
            _ = try await enter(walk, state, first: state == .off)
            try await walk.needPushSection(on: true, sentence)
            try await walk.shootPushes(name)
        }
    }

    /// "Don't Allow": the sentence, and the way to the system's settings.
    @MainActor
    func testForbidden() async throws {
        let walk = try Walk(self)
        _ = try await walk.beginPushes()
        _ = try await enter(walk, allow: false)
        try await walk.need(walk.element("push.blocked"), "push.blocked")
        XCTAssertEqual(walk.element("push.blocked").label, try walk.words("mobile.push.blocked"))
        XCTAssertEqual(walk.button("push.settings").label, try walk.words("mobile.push.open_system"))
        try await walk.needPushSection(on: true, "mobile.push.state_no_token")
        try await walk.shootPushes("forbidden")
        let settings = XCUIApplication(bundleIdentifier: "com.apple.Preferences")
        try await walk.tap("push.settings")
        try await walk.need("the button does not lead to the system's settings") {
            settings.state == .runningForeground
        }
        settings.terminate()
    }

    /// Apple gives the phone no address.
    @MainActor
    func testNoAddress() async throws {
        let walk = try Walk(self)
        _ = try await walk.beginPushes(.failure)
        _ = try await enter(walk)
        try await walk.needPushSection(on: true, "mobile.push.no_address")
        try await walk.shootPushes("no-address")
    }

    /// Each with its own state under one switch.
    @MainActor
    func testTwoAccounts() async throws {
        let walk = try Walk(self)
        _ = try await walk.beginPushes()
        _ = try await enter(walk)
        try await walk.goBack()
        walk.site = Mock.emptyName
        let second = try await walk.mock.start(scene: "empty")
        try await walk.mock.pushServer(second, .off)
        try await walk.openMenu()
        try await walk.pick("rail.add_server")
        try await walk.add(second)
        try await walk.signIn()
        try await walk.needRoomsTitle()
        try await walk.refuseSaving()
        try await walk.openAccount()
        try await walk.needPushLines([
            (Mock.demoName, "mobile.push.state_registered"), (Mock.emptyName, "mobile.push.state_server_off"),
        ])
        try await walk.shootPushes("two")
    }

    override func tearDown() { Walk.end() }
}
