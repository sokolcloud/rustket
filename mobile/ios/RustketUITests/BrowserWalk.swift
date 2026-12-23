import XCTest

/// Pass 7: the sign-in in the browser and links from outside, one sequence per test, each from a fresh start
/// on a server of its own: the simulator keeps the page's session by the server's address.
final class BrowserWalk: XCTestCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// The server's web app: the system's question, the page, whose account it is, signed in. A password
    /// half typed before does not make the system ask whether to save it over that question.
    @MainActor
    func testWebApp() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("services-modern")
        try await walk.expectEmptyForm(after: "the workspace was added")
        try await walk.fillForm(password: "half")
        try await walk.askForPage("login.browser")
        try await walk.shootSystem("web-01-question")
        try await walk.openPage()
        try await walk.shootSystem("web-02-page")
        try await walk.tapPage(.signIn)
        try await walk.expectConfirmation(server)
        try await walk.expectNoSaving()
        try await walk.shoot("web-03-confirmation", to: walk.button("confirm.refuse"))
        try await walk.accept()
        try await walk.needOnline()
        try await walk.shoot("web-04-home")
    }

    /// Refused at once; the browser is still signed in and comes back without a tap; accepted, signed out.
    @MainActor
    func testRefused() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("services-modern")
        try await walk.askForPage("login.browser")
        try await walk.openPage()
        try await walk.tapPage(.signIn)
        try await walk.expectConfirmation(server)
        try await walk.tap("confirm.refuse")
        try await walk.expectForm(after: "the refusal")
        try await walk.shoot("refused-01-form")

        try await walk.askForPage("login.browser")
        try await walk.answerQuestion("Continue")
        try await walk.expectConfirmation(server)
        try await walk.accept()
        try await walk.tap("home.signOut")
        try await walk.expectSignIn(server.address)
        try await walk.expectForm(after: "the sign-out")
    }

    /// CAS: no link comes back. The app asks the server, closes the window by itself, and nobody is asked.
    @MainActor
    func testCas() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("services")
        try await walk.askForPage("login.service.cas")
        try await walk.openPage()
        // Held, to see that the page alone does not end the window.
        try await walk.mock.answer(server, on: .login, how: .hold)
        try await walk.tapPage(.signIn)
        try await walk.needNoLinks()
        let ended = try await walk.wait(2) { !walk.isPageOpen }
        XCTAssertFalse(ended, "the window went before the server signed anybody in")
        try await walk.mock.answer(server, on: .login, how: .ok)
        try await walk.need("the app does not close the window", timeout: 60) { !walk.isPageOpen }
        XCTAssertFalse(walk.element("confirm.title").exists, "a question about a sign-in of the app's own")
        try await walk.expectHome(titled: Mock.demoName)
        try await walk.shoot("cas-01-home")
    }

    /// A server that keeps a SAML sign-in to itself: the window closed by hand, "Continue from browser".
    @MainActor
    func testSaml() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("services")
        try await walk.askForPage("login.service.saml")
        try await walk.openPage()
        try await walk.tapPage(.signIn)
        try await walk.needWelcome()
        try await walk.closePage()
        try await walk.expectPanel(after: "the window was closed")
        try await walk.shoot("saml-01-panel", to: walk.button("browser.cancel"))
        try await walk.askForPage("browser.continue", form: false)
        try await walk.answerQuestion("Continue")
        try await walk.expectConfirmation(server)
        try await walk.accept()
    }

    /// A service that comes back with a link: every way to end it without one, then the link.
    @MainActor
    func testService() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("services")
        try await walk.askForPage("login.service.keycloak")
        try await walk.answerQuestion("Cancel")
        try await walk.expectForm(after: "no to the question")

        try await walk.askForPage("login.service.keycloak")
        try await walk.openPage()
        try await walk.closePage()
        try await walk.expectForm(after: "the window was closed")

        try await walk.askForPage("login.service.keycloak")
        try await walk.openPage()
        try await walk.tapPage(.refuse)
        try await walk.expectForm(
            after: "the page refused", error: try walk.words("mobile.link.auth_error", ["error": Mock.refusal]))
        try await walk.shoot("service-01-refused", from: walk.element("login.error"))

        try await walk.askForPage("login.service.keycloak")
        XCTAssertFalse(walk.element("login.error").exists, "the last error still shows")
        try await walk.openPage()
        try await walk.tapPage(.signIn)
        try await walk.need("no way back from the page") { !walk.isPageOpen }
        try await walk.expectHome(titled: Mock.demoName)
    }

    /// The page signs in at a server that the app does not wait for.
    @MainActor
    func testOtherAddress() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("services-modern")
        try await walk.askForPage("login.browser")
        try await walk.openPage()
        try await walk.tapPage(.elsewhere)
        try await walk.expectForm(
            after: "another server's link",
            error: try walk.words("mobile.login.not_returned", ["server": server.address]))
        try await walk.shoot("elsewhere-01-form", from: walk.element("login.error"))
    }

    /// The panel's other two buttons.
    @MainActor
    func testPanel() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("services")
        try await walk.askForPage("login.service.saml")
        try await walk.openPage()
        try await walk.closePage()
        try await walk.expectPanel(after: "the window was closed")
        try await walk.askForPage("browser.again", form: false)
        try await walk.openPage()
        try await walk.closePage()
        try await walk.expectPanel(after: "the second window was closed")
        try await walk.tap("browser.cancel")
        try await walk.expectForm(after: "Cancel")
    }

    /// The app looks whether its window is still there, and never takes it for gone while it is: not under
    /// the system's question, on the home screen, on the way back, or when it is opened again.
    @MainActor
    func testWindowStays() async throws {
        let walk = try Walk(self)
        _ = try await walk.addWorkspace("services")
        try await walk.askForPage("login.service.saml")
        try await walk.expectToStay("the question") { walk.isAsked }
        try await walk.openPage()
        try await walk.expectToStay("the page") { walk.isPageOpen }
        XCUIDevice.shared.press(.home)
        try await walk.need("the app does not go to the background") { walk.app.state != .runningForeground }
        let back = try await walk.wait(3) { walk.app.state == .runningForeground }
        XCTAssertFalse(back, "the app came back by itself")
        walk.app.activate()
        try await walk.need("the page is gone after the background") { walk.isPageOpen }
        try await walk.expectToStay("the page after the background") { walk.isPageOpen }
        try await walk.closePage()
        try await walk.expectPanel(after: "the window was closed")
        try await walk.askForPage("browser.again", form: false)
        try await walk.expectToStay("the second question") { walk.isAsked }
        try await walk.openPage()
        try await walk.expectToStay("the page opened again") { walk.isPageOpen }
        // Still the window that the sign-in listens to.
        try await walk.tapPage(.signIn)
        try await walk.needWelcome()
        try await walk.closePage()
        try await walk.expectPanel(after: "the second window was closed")
    }

    /// Links from another app, none of which signs in: an unknown server, another address, an invite.
    @MainActor
    func testLinks() async throws {
        let walk = try Walk(self)
        let server = try await walk.addWorkspace("sign-in")
        try await walk.openUnknownServer()
        try await walk.expectNoKeyboard(after: "the link")
        try await walk.shoot("links-01-unknown", to: walk.button("addServer.cancel"))
        try await walk.tap("addServer.cancel")
        try await walk.expectSignIn(server.address)

        try await walk.openOtherAddress(server)
        try await walk.shoot("links-02-other-address")
        try await walk.answer("app.close")
        try await walk.needNoAlert()
        try await walk.expectSignIn(server.address)

        try walk.open(link: "rocketchat://invite?host=\(server.address)&path=invite/walk")
        try await walk.expectMessage("app.url_refused")
        try await walk.needMessageToGo()
        try await walk.expectSignIn(server.address)
        XCTAssertFalse(walk.element("addServer.address").exists, "an invite opens \"Add a workspace\"")
    }

    @MainActor
    override func tearDown() async throws {
        XCUIApplication().terminate()
    }
}
