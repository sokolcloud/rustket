import XCTest

/// Pass 4: the sequences of the sign-in, each from a fresh start, so that one that fails hides no other.
final class SignInWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// Refused twice, signed in, a restart without the password, signed out.
    @MainActor
    func testPassword() async throws {
        let walk = try Walk(self)
        let state = Walk.freshState()
        let server = try await walk.addWorkspace("sign-in", state: state)
        try await walk.expectEmptyForm(after: "the workspace was added")
        try await walk.shoot("password-01-form")

        try await walk.signIn(password: Mock.wrongPassword)
        try await walk.expectRefused("login", "errors.unauthorized")
        try await walk.shoot("password-02-wrong")

        // Held, to see that the first refusal is gone before the second comes.
        try await walk.mock.answer(server, on: .login, how: .hold)
        try await walk.signIn(password: Mock.wrongPassword)
        let signingIn = try walk.words("mobile.login.signing_in")
        try await walk.need("Sign in is not busy") { walk.button("login.submit").label == signingIn }
        XCTAssertFalse(walk.element("login.error").exists, "the last error still shows")
        XCTAssertFalse(walk.element("login.user").isEnabled, "the form takes something while it is sent")
        try await walk.mock.answer(server, on: .login, how: .ok)
        try await walk.expectRefused("login", "errors.unauthorized")

        try await walk.signIn()
        try await walk.expectHome(titled: Mock.demoName)
        XCTAssertEqual(walk.element("workspace.address").value as? String, server.address)
        try await walk.needOnline()
        try await walk.shoot("password-03-home")

        walk.launch(state: state)
        try await walk.expectHome(titled: Mock.demoName)
        try await walk.needOnline()
        try await walk.shoot("password-04-home-after-restart", audited: true)

        try await walk.tap("home.signOut")
        try await walk.expectSignIn(server.address)
        try await walk.expectEmptyForm(after: "the sign-out")
        XCTAssertFalse(walk.element("login.notice").exists, "a reason for a sign-out that was chosen")
        XCTAssertFalse(walk.app.alerts.firstMatch.exists, "a question although no password waits")
        try await walk.shoot("password-05-signed-out")
    }

    /// The server ends the session: its reason, and the way back in.
    @MainActor
    func testForcedLogout() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("sign-in")
        try await walk.signIn()
        try await walk.expectHome(titled: Mock.demoName)
        try await walk.needOnline()
        try await walk.mock.forceLogout(server)
        try await walk.need(walk.element("login.notice"), "login.notice")
        XCTAssertEqual(walk.element("login.notice").label, try walk.words("app.force_logout"))
        try await walk.expectSignIn(server.address)
        try await walk.expectEmptyForm(after: "the server signed out")
        try await walk.shoot("forced-01-signed-out")
        try await walk.signIn()
        try await walk.expectHome(titled: Mock.demoName)
    }

    /// Cancelled; five wrong codes, a new mail, the right code.
    @MainActor
    func testMailedCode() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("two-factor-mail")
        try await walk.signIn()
        try await walk.expectEmptyPrompt(after: "the password")
        try await walk.shoot("mail-01-prompt")
        try await walk.tap("code.cancel")
        try await walk.expectEmptyForm(after: "Cancel", user: true)
        try await walk.signIn()
        try await walk.expectEmptyPrompt(after: "the password")

        for _ in 1...4 {
            try await walk.submitCode(Mock.wrongCode)
            try await walk.expectRefused("code", "errors.two_factor_invalid")
        }
        try await walk.shoot("mail-02-wrong")
        try await walk.submitCode(Mock.wrongCode)
        let tooMany = try walk.words("mobile.error.two_factor_attempts")
        try await walk.need("no word about too many codes") {
            walk.element("code.error").exists && walk.element("code.error").label == tooMany
        }
        try await walk.expectEmptyPrompt(after: "the fifth code")
        XCTAssertFalse(walk.element("code.help").exists, "the dead code is still asked for")
        XCTAssertFalse(walk.element("code.expiry").exists, "the dead code is still valid")
        try await walk.shoot("mail-03-too-many")

        let asked = Date()
        try await walk.tap("code.resend")
        try await walk.expectMessage("login.tfa_resent", since: asked)
        // First of all: on a slow Mac a question takes seconds, and the message goes by itself.
        try await walk.closeMessage()
        XCTAssertFalse(walk.element("code.error").exists, "the last error still shows")
        try await walk.submitCode(Mock.code)
        try await walk.expectHome(titled: Mock.demoName)
    }

    /// Two workspaces of one name: told apart by the address, and one of them removed.
    @MainActor
    func testWorkspaces() async throws {
        let walk = try Walk(self)
        let first = try await walk.addWorkspace("sign-in")
        try await walk.signIn()
        try await walk.expectHome(titled: Mock.demoName)
        try await walk.openMenu()
        try await walk.shoot("workspaces-01-one")
        try await walk.pick("rail.add_server")
        try await walk.expectEmptyForm(cancellable: true)
        let second = try await walk.mock.start(scene: "sign-in")
        try await walk.add(second)
        try await walk.signIn()
        try await walk.expectHome(titled: second.address)
        XCTAssertFalse(walk.element("workspace.address").exists, "the address twice")
        try await walk.shoot("workspaces-02-same-name")

        try await walk.openMenu()
        try await walk.need(walk.line(first), "line of the first workspace")
        XCTAssertTrue(walk.line(second).isSelected, "the shown workspace is not checked")
        XCTAssertFalse(walk.line(first).isSelected, "the other workspace is checked")
        try await walk.shoot("workspaces-03-two")
        walk.line(first).tap()
        try await walk.expectHome(titled: first.address)

        try await walk.tap("home.remove")
        try await walk.needAlert("app.remove_title")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
        try await walk.expectHome(titled: first.address)
        try await walk.openMenu()
        try await walk.pick("status_menu.remove_server")
        try await walk.needAlert("app.remove_title")
        try await walk.shoot("workspaces-04-remove")
        try await walk.answer("app.remove_confirm")
        // The name is the other one's alone again, and its rooms show: "My account" went with the workspace.
        let rooms = try walk.roomsTitle(Mock.demoName)
        try await walk.need("the workspace is not removed") {
            walk.element("rooms.title").exists && walk.element("rooms.title").label == rooms
        }
        XCTAssertFalse(walk.element("home.user").exists, "\"My account\" is open for the next workspace")
        try await walk.expectHome(titled: Mock.demoName)
        XCTAssertEqual(walk.element("workspace.address").value as? String, second.address)
        try await walk.openMenu()
        XCTAssertFalse(walk.line(first).exists, "the removed workspace is in the menu")
    }

    /// What was typed for one workspace is in no field of another. On the way back only the name is there.
    @MainActor
    func testHalfTyped() async throws {
        let walk = try Walk(self)
        let first = try await walk.addWorkspace("two-factor-app")
        let second = try await walk.mock.start(scene: "two-factor-app")
        try await walk.openMenu()
        try await walk.pick("rail.add_server")
        try await walk.add(second)
        try await walk.expectEmptyForm(after: "the second workspace was added")

        try await walk.choose(first)
        try await walk.expectSignIn(first.address)
        try await walk.fillForm(password: Mock.password)
        try await walk.shoot("typed-01-form")
        try await walk.choose(second, typed: true)
        try await walk.expectSignIn(second.address)
        try await walk.expectEmptyForm(after: "the switch")
        try await walk.shoot("typed-02-other-form")
        try await walk.choose(first)
        try await walk.expectSignIn(first.address)
        try await walk.expectEmptyForm(after: "the way back", user: true)

        // Both at the code.
        try await walk.signIn()
        try await walk.expectEmptyPrompt(after: "the password")
        try await walk.choose(second)
        try await walk.expectSignIn(second.address)
        try await walk.signIn()
        try await walk.expectEmptyPrompt(after: "the password")
        try await walk.fill("code.field", "123")
        try await walk.shoot("typed-03-code")
        try await walk.choose(first)
        try await walk.needAddress(first)
        try await walk.expectEmptyPrompt(after: "the switch")
        try await walk.shoot("typed-04-other-code")
        try await walk.choose(second)
        try await walk.needAddress(second)
        try await walk.expectEmptyPrompt(after: "the way back")
        try await walk.submitCode(Mock.code)
        try await walk.expectHome(titled: second.address)
    }

    /// An encryption password that nobody has seen yet: both ways out warn, and "Cancel" keeps it.
    @MainActor
    func testNewKeys() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("new-keys")
        try await walk.signIn()
        try await walk.expectHome(titled: Mock.demoName)
        try await walk.needKeys(server)

        try await walk.tap("home.signOut")
        try await walk.needAlert("e2e.sign_out_warning_title")
        try await walk.shoot("keys-01-sign-out")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
        try await walk.expectHome(titled: Mock.demoName)

        try await walk.tap("home.remove")
        try await walk.needAlert("e2e.sign_out_warning_title")
        try await walk.shoot("keys-02-remove")
        try await walk.answer("e2e.remove_anyway")
        try await walk.needAlert("app.remove_title")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
        try await walk.expectHome(titled: Mock.demoName)

        // The password still waits.
        try await walk.tap("home.signOut")
        try await walk.needAlert("e2e.sign_out_warning_title")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()
    }

    override func tearDown() { Walk.end() }
}
