import XCTest

/// Passes 5 and 6: every state of the sign-in and of what follows it in another language, look and
/// text size; pass 6 also turns the phone.
final class SignInGalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testForm() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("sign-in")
        try await walk.expectEmptyForm(after: "the workspace was added")
        try await walk.shoot("form-01-empty", to: walk.button("login.submit"))
        try await walk.shootSignInKeyboard("form-02-keyboard")

        try await walk.fillForm(password: Mock.wrongPassword)
        try await walk.expectAboveKeyboard(["login.password", "login.submit"])
        walk.expectGrown("login.password")
        try await walk.shoot("form-03-typed", still: false)
        try await walk.mock.answer(server, on: .login, how: .hold)
        try await walk.tap("login.submit")
        let signingIn = try walk.words("mobile.login.signing_in")
        try await walk.need("Sign in is not busy") { walk.button("login.submit").label == signingIn }
        try await walk.expectNoKeyboard(after: "Sign in")
        try await walk.shoot("form-04-busy", from: walk.button("login.submit"), audited: true, still: false)
        try await walk.mock.answer(server, on: .login, how: .ok)
        try await walk.expectRefused("login", "errors.unauthorized")
        try await walk.shoot("form-05-refused", from: walk.element("login.error"), to: walk.button("login.submit"))

        // The app gives a sign-in up after 60 seconds, and the audit may take as long: one for it alone,
        // however it ends.
        try await walk.mock.answer(server, on: .login, how: .hold)
        try await walk.signIn(password: Mock.wrongPassword)
        try await walk.need("Sign in is not busy") { walk.button("login.submit").label == signingIn }
        try walk.auditAlone("form-04-busy")
        try await walk.mock.answer(server, on: .login, how: .ok)
        try await walk.need(walk.element("login.error"), "login.error")
        try await walk.expectEmptyForm(after: "the held sign-in", user: true)

        guard walk.pass.hasPrefix("6") else { return }
        try await walk.turn()
        try await walk.shoot("form-06-landscape", to: walk.button("login.submit"))
        // The field grows with its first letter, which here comes long after the keyboard.
        let field = walk.element("login.password")
        XCTAssertTrue(walk.reach(field), "login.password cannot be reached by scrolling")
        try await walk.openKeyboard(field, "login.password")
        try await Task.sleep(for: .seconds(3))
        try await walk.fill("login.password", Mock.password)
        try await walk.expectAboveKeyboard(["login.password"])
        try await walk.shoot("form-07-landscape-keyboard")
    }

    /// The ways to sign in: not here yet, not to be had, and there after "Retry".
    @MainActor
    func testOptions() async throws {
        let walk = try Walk(self)
        let state = Walk.freshState()
        let server = try await walk.addWorkspace("sign-in", state: state)
        try await walk.mock.answer(server, on: .options, how: .hold)
        let sent = Date()
        walk.launch(state: state)
        try await walk.need(walk.element("login.loading"), "login.loading")
        XCTAssertFalse(walk.element("login.user").exists, "a form before the server told of one")
        try await walk.shoot("options-01-loading", still: false)
        _ = try await walk.isUnderWay("options-01-loading", since: sent) { walk.element("login.loading").exists }

        try await walk.mock.answer(server, on: .options, how: .cut)
        walk.launch(state: state)
        try await walk.need(walk.button("login.retry"), "login.retry")
        try await walk.shoot("options-02-failed", from: walk.element("login.options"), to: walk.button("login.retry"))
        // Held until the tap: the app asks again by itself too, and an answer would take the button away.
        try await walk.mock.answer(server, on: .options, how: .hold)
        try await walk.tap("login.retry")
        try await walk.mock.answer(server, on: .options, how: .ok)
        try await walk.expectSignIn(server.address)
        try await walk.need("the failure stays") { !walk.button("login.retry").exists }
        try await walk.expectEmptyForm(after: "Retry")

        guard walk.pass.hasPrefix("6") else { return }
        try await walk.turn()
        try await walk.fill("login.user", "ab")
        try await walk.expectAboveKeyboard(["login.user"])
        try await walk.shoot("options-03-landscape-user")
    }

    @MainActor
    func testAppCode() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("two-factor-app")
        try await walk.shootPrompt("app-01-prompt", help: walk.words("login.tfa_totp_help"))
        try await walk.fill("code.field", Mock.wrongCode)
        try await walk.expectAboveKeyboard(["code.field", "code.submit"])
        walk.expectGrown("code.field")
        try await walk.shoot("app-02-keyboard", still: false)
        try await walk.tap("code.submit")
        try await walk.expectRefused("code", "errors.two_factor_invalid")
        try await walk.shoot("app-03-refused", from: walk.element("code.error"), to: walk.button("code.cancel"))

        guard walk.pass.hasPrefix("6") else { return }
        try await walk.turn()
        try await walk.shoot("app-04-landscape", to: walk.button("code.cancel"))
        try await walk.fill("code.field", Mock.code)
        try await walk.expectAboveKeyboard(["code.field"])
        try await walk.shoot("app-05-landscape-keyboard")
    }

    @MainActor
    func testMailedCode() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("two-factor-mail")
        try await walk.shootPrompt("mail-01-prompt", help: walk.words("login.tfa_email_help", ["who": Mock.userName]))
        try await walk.fill("code.field", Mock.wrongCode)
        try await walk.expectAboveKeyboard(["code.field", "code.submit"])
        walk.expectGrown("code.field")
        try await walk.shoot("mail-02-keyboard", still: false)
        try await walk.tap("code.submit")
        try await walk.expectRefused("code", "errors.two_factor_invalid")
        let last = walk.button("code.cancel")
        let message = walk.element("message.text")
        var isTaken = false
        // The message closes by itself after 10 s, and on a slow machine the way to the last button and the
        // picture can take as long: then once more, from nearer.
        for _ in 0..<3 where !isTaken {
            try await walk.tap("code.resend")
            try await walk.expectMessage("login.tfa_resent")
            XCTAssertTrue(walk.reach(last), "the message lies over the last button")
            let end = last.frame.maxY
            let order = try walk.order(of: ["message.text", "message.close"])
            guard let top = Walk.place(message)?.minY else { continue }
            try await walk.shoot("mail-03-message", audited: true, still: false)
            guard message.exists else { continue }
            isTaken = true
            XCTAssertLessThan(end, top, "the message over the last button")
            XCTAssertEqual(order, ["message.text", "message.close"], "the order in which the message is read")
        }
        XCTAssertTrue(isTaken, "the message was gone before its picture was taken, three times")
    }

    @MainActor
    func testOldMail() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("two-factor-mail-old")
        try await walk.shootPrompt("old-mail", help: walk.words("mobile.login.tfa_email_not_sent"))
        let expiry = walk.element("code.expiry")
        XCTAssertTrue(expiry.exists, "nothing about how long the old code is valid")
        let sentence = try walk.words("mobile.login.tfa_expires").components(separatedBy: "%{time}")
        XCTAssertTrue(
            expiry.label.hasPrefix(sentence[0]) && expiry.label.hasSuffix(sentence[sentence.count - 1])
                && expiry.label.contains(where: \.isNumber), "the validity: \(expiry.label)")
    }

    @MainActor
    func testExpiredMail() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("two-factor-mail-expired")
        try await walk.shootPrompt("expired-mail", help: nil)
        XCTAssertEqual(walk.element("code.expiry").label, try walk.words("mobile.login.tfa_expired"))
    }

    @MainActor
    func testPasswordAgain() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("two-factor-password")
        try await walk.shootPrompt("password-again", help: walk.words("login.tfa_password_help"))
        XCTAssertEqual(walk.element("code.field").elementType, .secureTextField)
    }

    /// "My account", the menu, the question before a removal, and the end by the server.
    @MainActor
    func testHome() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("sign-in")
        try await walk.signIn()
        try await walk.expectHome(titled: Mock.demoName)
        try await walk.needOnline()
        try await walk.shoot("home-01", to: walk.button("home.remove"))
        try await walk.openMenu()
        try await walk.shoot("home-02-menu")
        try await walk.pick("status_menu.remove_server")
        try await walk.needAlert("app.remove_title")
        try await walk.shoot("home-03-remove")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()

        try await walk.mock.forceLogout(server)
        try await walk.need(walk.element("login.notice"), "login.notice")
        XCTAssertEqual(walk.element("login.notice").label, try walk.words("app.force_logout"))
        try await walk.expectSignIn(server.address)
        try await walk.shoot("home-04-signed-out", to: walk.button("login.submit"))
    }

    @MainActor
    func testWarnings() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("new-keys")
        try await walk.signIn()
        try await walk.expectHome(titled: Mock.demoName)
        try await walk.needKeys(server)
        for (name, id) in [("warning-01-sign-out", "home.signOut"), ("warning-02-remove", "home.remove")] {
            try await walk.tap(id)
            try await walk.needAlert("e2e.sign_out_warning_title")
            try await walk.shoot(name)
            try await walk.answer("app.cancel")
            try await walk.needNoAlert()
        }
    }

    /// All the ways in, from the title to the last button.
    @MainActor
    func testServices() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("services")
        try await walk.expectServices()
        try await walk.shoot("services-01-top")
        // The smaller text shows the middle already.
        for (name, id) in [("services-02-middle", "login.service.departments"), ("services-03-end", "login.browser")]
        where !walk.isShown(walk.button(id)) {
            XCTAssertTrue(walk.reach(walk.button(id)), "\(id) cannot be reached by scrolling")
            try await walk.shoot(name)
        }
    }

    /// A server that takes no password.
    @MainActor
    func testServicesOnly() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("services-only", form: false)
        try await walk.expectServices()
        XCTAssertFalse(walk.element("login.password").exists, "a password for a server that takes none")
        try await walk.shoot("services-only", to: walk.button("login.browser"))
    }

    /// The window of a SAML sign-in closed by hand.
    @MainActor
    func testBrowserPanel() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("services")
        try await walk.askForPage("login.service.saml")
        try await walk.openPage()
        try await walk.closePage()
        try await walk.expectPanel(after: "the window was closed")
        try await walk.shoot("panel", from: walk.element("browser.title"), to: walk.button("browser.cancel"))
    }

    @MainActor
    func testConfirmation() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("services-modern")
        try await walk.askForPage("login.browser")
        try await walk.openPage()
        try await walk.tapPage(.signIn)
        try await walk.expectConfirmation(server)
        // Pass 7 has the picture with "Sign in" off.
        try await walk.need("\"Sign in\" does not wake up", timeout: 10) { walk.button("confirm.accept").isEnabled }
        try await walk.shoot(
            "confirmation-01", from: walk.element("confirm.title"), to: walk.button("confirm.refuse"))

        guard walk.pass.hasPrefix("6") else { return }
        try await walk.turn()
        try await walk.shoot(
            "confirmation-02-landscape", from: walk.element("confirm.title"), to: walk.button("confirm.refuse"))
    }

    /// What a link from outside leads to.
    @MainActor
    func testLinks() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("sign-in")
        try await walk.openOtherAddress(server)
        try await walk.shoot("link-01-other-address")
        try await walk.answer("app.close")
        try await walk.needNoAlert()
        try await walk.openUnknownServer()
        try await walk.shoot(
            "link-02-notice", from: walk.element("addServer.notice"), to: walk.button("addServer.cancel"))
    }

    override func tearDown() { Walk.end() }
}
