import XCTest

/// Pass 1: a first start up to the sign-in of a workspace, two restarts, and the terms after the background.
final class FirstStartWalk: XCTestCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testFirstStart() async throws {
        let walk = try Walk(self)
        let address = try await walk.mock.start(scene: "demo").address
        let state = Walk.freshState()

        walk.launch(state: state)
        try await walk.need(walk.element("terms.title"), "terms.title")
        try await walk.shoot("01-terms-top")
        XCTAssertTrue(walk.reach(walk.button("terms.agree")), "\"I agree\" cannot be reached by scrolling")
        try await walk.shoot("02-terms-end")
        try await walk.acceptTerms()

        try await walk.expectEmptyForm(cancellable: false)
        try await walk.shoot("03-form-empty")
        try await walk.shootKeyboard("04-form-keyboard")
        try await walk.shootError("05-form-error")
        try await walk.shootProbeAndCancel("06-probe")

        try await walk.type(address)
        try await walk.connectToMock()
        walk.expectNewServer()
        try await walk.shoot("07-found", from: walk.element("addServer.found"), to: walk.button("addServer.back"))
        try await walk.tap("addServer.back")
        try await walk.need(walk.element("addServer.address"), "addServer.address")
        try await walk.expectNoKeyboard(after: "Back")
        XCTAssertEqual(walk.element("addServer.address").value as? String, address, "the address after Back")
        try await walk.shoot("08-form-after-back")
        try await walk.connectToMock()
        walk.expectNewServer()
        try await walk.tap("addServer.add")
        try await walk.expectSignIn(address)
        try await walk.shoot("09-sign-in")

        walk.launch(state: state)
        try await walk.expectSignIn(address)
        try await walk.shoot("10-sign-in-after-restart", audited: true)

        walk.launch(state: state, adding: true)
        try await walk.need(walk.element("addServer.address"), "addServer.address")
        try await walk.expectEmptyForm(cancellable: true)
        try await walk.shoot("11-form-with-cancel")
        try await walk.type(address)
        try await walk.connectToMock()
        walk.expectKnownServer()
        try await walk.shoot(
            "12-already-added", from: walk.element("addServer.found"), to: walk.button("addServer.back"))
        try await walk.tap("addServer.back")
        try await walk.need(walk.button("addServer.cancel"), "addServer.cancel")
        try await walk.expectNoKeyboard(after: "Back")
        try await walk.tap("addServer.cancel")
        try await walk.expectSignIn(address)
        try await walk.shoot("13-sign-in-after-cancel", audited: true)

        walk.launch(state: Walk.freshState())
        try await walk.need(walk.element("terms.title"), "terms.title")
        let process = walk.process
        XCTAssertNotNil(process)
        XCUIDevice.shared.press(.home)
        try await walk.need("the app does not go to the background") {
            walk.app.state == .runningBackground || walk.app.state == .runningBackgroundSuspended
        }
        walk.app.activate()
        try await walk.need("the app does not come back") { walk.app.state == .runningForeground }
        try await walk.need(walk.element("terms.title"), "terms.title")
        XCTAssertTrue(walk.button("terms.agree").exists, "no \"I agree\" after the background")
        // An app that has died in the background starts again and shows the same.
        XCTAssertEqual(walk.process, process, "the app started anew")
        try await walk.shoot("14-terms-after-background", audited: true)
    }

    @MainActor
    override func tearDown() async throws {
        XCUIApplication().terminate()
    }
}
