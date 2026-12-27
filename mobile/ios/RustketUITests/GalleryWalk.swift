import XCTest

/// Passes 2 and 3: every state of the terms and of "Add a workspace" in another language, look and text size; pass 3 also
/// turns the phone.
final class GalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testGallery() async throws {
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
        try await walk.shoot("03-form-empty", to: walk.button("addServer.connect"))
        try await walk.shootKeyboard("04-form-keyboard")
        try await walk.shootError("05-form-error")
        try await walk.shootProbeAndCancel("06-probe")

        try await walk.type(address)
        try await walk.connectToMock()
        walk.expectNewServer()
        try await walk.shoot("07-found", from: walk.element("addServer.found"), to: walk.button("addServer.back"))
        try await walk.tap("addServer.add")
        try await walk.expectSignIn(address)

        walk.launch(state: state, adding: true)
        try await walk.need(walk.element("addServer.address"), "addServer.address")
        try await walk.expectEmptyForm(cancellable: true)
        try await walk.type(address)
        try await walk.connectToMock()
        walk.expectKnownServer()
        try await walk.shoot(
            "08-already-added", from: walk.element("addServer.found"), to: walk.button("addServer.back"))

        if walk.pass.hasPrefix("3") { try await landscape(walk) }
    }

    @MainActor
    private func landscape(_ walk: Walk) async throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        walk.launch(state: Walk.freshState())
        try await walk.need(walk.element("terms.title"), "terms.title")
        try await walk.needTurned(to: .landscapeLeft)
        try await walk.shoot("09-terms-landscape")
        XCTAssertTrue(walk.reach(walk.button("terms.agree")), "\"I agree\" cannot be reached in landscape")
        try await walk.shoot("10-terms-end-landscape")
        try await walk.acceptTerms()
        try await walk.expectEmptyForm(cancellable: false)
        try await walk.shoot("11-form-landscape", to: walk.button("addServer.connect"))
        // The form is higher than what the keyboard leaves: the field that is typed in is seen.
        try await walk.type("ab")
        walk.typedInto = "addServer.address"
        try await walk.expectAboveKeyboard(["addServer.address"])
        try await walk.shoot("12-form-landscape-keyboard")
    }

    override func tearDown() { Walk.end() }
}
