import RustketCore
import XCTest

@testable import RustketKit

/// The sign-ins in the browser over the real core. The test plays the pages: it knows what the window
/// would give back.
@MainActor
final class BrowserFlowTests: FlowTestCase {
    private var mock: MockServer!
    private var account: AccountModel!

    private var app: AppModel { phone.app }
    private var window: FakeWindow { phone.window }
    private var login: LoginModel { account.login }
    private var panel: LoginPanel? { account.state.login.map { LoginRules.panel($0, login) } }

    override func tearDown() async throws {
        account = nil
        mock = nil
        try await super.tearDown()
    }

    /// At the form of a new server.
    private func atTheForm(_ scene: String) async throws {
        mock = try await MockServer.start(scene: scene)
        try await phone.start()
        try await phone.acceptTerms()
        account = try await phone.add(mock.url)
    }

    private func service(_ name: String) throws -> LoginService {
        try XCTUnwrap(account.state.login?.options?.services.first { $0.name == name })
    }

    /// The tap, up to the open window.
    private func begin(_ service: LoginService?, line: UInt = #line) async {
        let opened = window.opened.count
        await login.begin(service)
        XCTAssertNil(login.error?.key, line: line)
        XCTAssertEqual(window.opened.count, opened + 1, line: line)
        XCTAssertTrue(app.browser.isUp, line: line)
    }

    /// The window gives a link back and goes.
    private func comeBack(_ link: String) async throws {
        window.finish(.returned(link))
        try await waitUntil("the link's answer", timeout: 30) { !login.returning }
    }

    private func confirmationId() throws -> UInt64 { try XCTUnwrap(account.state.login?.confirmation?.id) }

    private func assertSignedIn(line: UInt = #line) {
        XCTAssertNil(login.error?.key, line: line)
        XCTAssertEqual(account.state.phase, .signedIn, line: line)
        XCTAssertEqual(app.screen, .home(id: account.id), line: line)
        XCTAssertNil(login.browser, line: line)
        XCTAssertNil(login.choice, line: line)
    }

    /// A link of a workspace that nobody has.
    private var strangersLink: String { "rocketchat://auth?host=\(mock.url)&userId=stranger&token=inventedToken" }

    // 5. The web app and the confirmation

    func testTheTokenLinkAsksAndSignsIn() async throws {
        try await atTheForm("services-modern")
        await begin(nil)
        try await comeBack(mock.link)
        XCTAssertEqual(panel, .confirmation)
        let id = try confirmationId()
        XCTAssertEqual(account.state.login?.confirmation?.username, "maya")
        var gate = ConfirmGate()
        let now = ContinuousClock.now
        gate.shown(id, at: now)
        XCTAssertFalse(gate.accepts(id, at: now + .milliseconds(999)))
        XCTAssertTrue(gate.accepts(id, at: now + .seconds(1)))
        await login.confirm(id, accept: true)
        assertSignedIn()
        try await phone.loaded(account, holds: Self.demo)
    }

    func testARefusedAccountIsNotSignedIn() async throws {
        try await atTheForm("services-modern")
        await begin(nil)
        try await comeBack(mock.link)
        await login.confirm(try confirmationId(), accept: false)
        XCTAssertNil(login.error)
        XCTAssertEqual(account.state.phase, .signedOut(reason: nil))
        try await waitUntil("the form") { panel == .form }
        // The link is worth nothing any more, also from outside.
        app.handleLink(mock.link)
        try await quietWindow()
        XCTAssertNil(account.state.login?.confirmation)
        XCTAssertNil(app.messages.current)
    }

    func testASecondLinkFromOutsideEndsTheSignIn() async throws {
        try await atTheForm("services-modern")
        await begin(nil)
        try await comeBack(mock.link)
        XCTAssertEqual(panel, .confirmation)
        app.handleLink(strangersLink)
        try await waitUntil("the message", timeout: 30) { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text.key, "deeplink.duplicate_token")
        try await waitUntil("the form") { panel == .form }
        XCTAssertNil(login.browser)
        phone.closeMessages()
    }

    func testALinkNobodyWaitsForDoesNothing() async throws {
        try await atTheForm("services-modern")
        let asked = try await mock.count("GET", "/api/v1/me")
        app.handleLink(mock.link)
        try await quietWindow()
        XCTAssertEqual(panel, .form)
        XCTAssertNil(app.messages.current)
        XCTAssertNil(login.error)
        let after = try await mock.count("GET", "/api/v1/me")
        XCTAssertEqual(after, asked)
    }

    // 6. From outside while the window is open

    func testLinksFromOutsideAreDroppedUnderTheWindow() async throws {
        try await atTheForm("services-modern")
        await begin(nil)
        app.handleLink("rocketchat://room?host=\(mock.url)&rid=R1&path=channel/general")
        app.handleLink(strangersLink)
        try await quietWindow()
        XCTAssertTrue(app.browser.isUp)
        XCTAssertEqual(window.closes, 0)
        XCTAssertNil(account.state.login?.confirmation)
        try await comeBack(mock.link)
        await login.confirm(try confirmationId(), accept: true)
        assertSignedIn()
        phone.expectedLog = Array(repeating: "link dropped: a sign-in is in the browser", count: 2)
    }

    // 7. What does not fit, and what fails

    func testAWindowThatBringsNothingOfUse() async throws {
        try await atTheForm("services")
        await begin(nil)
        try await comeBack("rocketchat://auth?host=http://127.0.0.1:1&userId=u&token=inventedToken")
        XCTAssertEqual(login.error?.key, "mobile.login.not_returned")
        try await waitUntil("the form") { panel == .form && account.state.login?.browser == nil }

        await begin(try service("keycloak"))
        try await comeBack("rocketchat://auth?host=\(mock.url)/&type=oauth&error=access_denied")
        XCTAssertEqual(login.error?.key, "mobile.link.auth_error")
        XCTAssertEqual(login.tries, 2)
        try await waitUntil("the form") { panel == .form && account.state.login?.browser == nil }

        try await mock.answer(.me, .cut)
        await begin(nil)
        try await comeBack(mock.link)
        XCTAssertEqual(login.error?.key, "errors.network")
        XCTAssertEqual(login.tries, 3)
        XCTAssertEqual(panel, .browser)
        try await mock.answer(.me, .ok)
        login.openAgain()
        XCTAssertNil(login.error)
        XCTAssertTrue(window.opened.last == window.opened.dropLast().last, "another address")
        try await comeBack(mock.link)
        await login.confirm(try confirmationId(), accept: true)
        assertSignedIn()
        phone.expectedLog = ["link of the window failed: network"]
    }

    func testAServiceThatCannotStart() async throws {
        try await atTheForm("services")
        await login.begin(try service("unfinished"))
        XCTAssertEqual(login.error?.key, "mobile.error.internal")
        XCTAssertEqual(panel, .form)
        XCTAssertEqual(window.opened.count, 0)
        phone.expectedLog = ["browser sign-in not begun: invalidArgument"]
    }

    // 8. The polled ones

    func testCasSignsInUnderTheOpenPage() async throws {
        try await atTheForm("services-only")
        XCTAssertEqual(account.state.login?.options?.form, false)
        await begin(try service("cas"))
        XCTAssertEqual(account.state.login?.browser, .polling)
        try await MockServer.signInAtCas(try XCTUnwrap(window.opened.last))
        try await waitUntil("signed in", timeout: 30) { account.state.phase == .signedIn }
        XCTAssertEqual(window.closes, 1)
        XCTAssertFalse(app.browser.isUp)
        assertSignedIn()
        XCTAssertNil(app.messages.current)
    }

    func testCasGoesOnAfterThePersonClosedIt() async throws {
        try await atTheForm("services")
        await begin(try service("cas"))
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
        XCTAssertNil(login.error)
        try await MockServer.signInAtCas(try XCTUnwrap(window.opened.last))
        try await waitUntil("signed in", timeout: 30) { account.state.phase == .signedIn }
        assertSignedIn()
    }

    func testFlaggedSamlIsContinuedFromTheBrowser() async throws {
        try await atTheForm("services")
        await begin(try service("saml"))
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
        let browser = try XCTUnwrap(account.state.login?.browser)
        XCTAssertTrue(LoginText.offersContinue(browser, login.browser))
        await login.continueFromBrowser()
        XCTAssertEqual(window.opened.count, 2)
        XCTAssertEqual(account.state.login?.browser, .deepLink)
        try await comeBack(mock.link)
        XCTAssertEqual(panel, .confirmation)
        await login.confirm(try confirmationId(), accept: true)
        assertSignedIn()
    }

    func testUnflaggedSamlThatIsClosedIsOver() async throws {
        try await atTheForm("services-modern")
        await begin(try service("saml"))
        window.finish(.closed)
        XCTAssertEqual(panel, .form)
        XCTAssertNil(login.error)
        try await waitUntil("over") { account.state.login?.browser == nil }
        XCTAssertEqual(panel, .form)
    }

    // 9. Two workspaces

    func testAnotherWorkspacesSignInWaitsForTheWindow() async throws {
        try await atTheForm("services")
        let first = try XCTUnwrap(account)
        await begin(try service("cas"))
        let page = try XCTUnwrap(window.opened.last)
        window.finish(.closed)
        let other = try await MockServer.start(scene: "services")
        account = try await phone.add(other.url)
        await begin(nil)
        try await MockServer.signInAtCas(page)
        try await waitUntil("the first signed in", timeout: 30) { first.state.phase == .signedIn }
        try await quietWindow()
        XCTAssertTrue(app.browser.isUp)
        XCTAssertEqual(window.closes, 0)
        XCTAssertEqual(app.screen, .login(id: account.id))
        window.finish(.closed)
        XCTAssertEqual(app.screen, .home(id: first.id))
    }

    /// The core ends the sign-in that the link was for; the other workspace's is not the only one left.
    func testAStrangersLinkEndsNoOtherWorkspacesSignIn() async throws {
        try await atTheForm("services")
        let first = try XCTUnwrap(account)
        let link = strangersLink
        try await mock.answer(.me, .cut)
        await begin(nil)
        try await comeBack(mock.link)
        XCTAssertEqual(panel, .browser)
        try await mock.answer(.me, .ok)
        let other = try await MockServer.start(scene: "services")
        account = try await phone.add(other.url)
        await begin(try service("cas"))
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)

        app.handleLink(link)
        try await waitUntil("the first one ended", timeout: 30) { first.login.browser == nil }
        try await quietWindow()
        XCTAssertNil(first.state.login?.browser)
        XCTAssertNotNil(login.browser)
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(app.screen, .login(id: account.id))
        XCTAssertNil(app.messages.current)
        try await MockServer.signInAtCas(try XCTUnwrap(window.opened.last))
        try await waitUntil("signed in", timeout: 30) { account.state.phase == .signedIn }
        phone.expectedLog = ["link of the window failed: network", "link failed: unauthorized"]
    }

    // The links' outcomes over the real core, as `LinksTest` on Android

    func testRoomsServersAndTextsThatAreNoLink() async throws {
        mock = try await MockServer.start(scene: "services")
        let dirs = try TempDirs()
        defer { dirs.remove() }
        let rustket = try Rustket.withMemorySecrets(dirs: dirs.host)
        let core = FacadeCore(rustket)
        let room = "rocketchat://room?host=\(mock.url)&rid=R1&path=channel/general"
        let early = await failure { try await core.handleUrl(room) }
        guard case .NotInitialized? = early as? FfiError else { return XCTFail("before the start") }
        _ = try await core.start()
        let account = try await core.addServer(try await core.probeServer(mock.url))
        let opened = try await core.handleUrl(room)
        XCTAssertEqual(
            opened, .openRoom(serverId: account.serverId(), rid: "R1", path: "channel/general", messageId: nil))
        let unknown = try await core.handleUrl("rocketchat://room?host=https://chat.example.com&rid=R1")
        XCTAssertEqual(unknown, .offerAddServer(url: "https://chat.example.com"))
        let link = mock.link
        for text in ["not a link", "", "https://example.com/", "rocketchat://auth", link] {
            let outcome = try await core.handleUrl(text)
            XCTAssertTrue(outcome == .ignored, "a text that is no link for us")
        }
        try await core.suspend()
    }
}
