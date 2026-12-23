import XCTest

/// The steps of a sign-in in the browser. Of its window only the links of the mock's page are read: an
/// address in it may hold what signs somebody in, so none reaches a message or a file.
extension Walk {
    /// The links of the mock's pages.
    enum PageLink: String {
        case signIn = "Sign in"
        case elsewhere = "Sign in at another address"
        case refuse = "Refuse"
    }

    /// The server's services in its order, under them its web app.
    func expectServices(file: StaticString = #filePath, line: UInt = #line) async throws {
        try await need(button("login.browser"), "login.browser")
        var above = -CGFloat.infinity
        for service in Mock.services {
            let button = button("login.service.\(service.name)")
            guard button.exists else {
                XCTFail("no button for \(service.name)", file: file, line: line)
                continue
            }
            XCTAssertEqual(
                button.label, try words("login.continue_with", ["service": service.label]), file: file, line: line)
            XCTAssertGreaterThan(
                button.frame.minY, above, "\(service.name) is not in its place", file: file, line: line)
            above = button.frame.minY
        }
        XCTAssertEqual(button("login.browser").label, try words("login.browser"), file: file, line: line)
        XCTAssertGreaterThan(
            button("login.browser").frame.minY, above, "the web app is not last", file: file, line: line)
    }

    // The system's question

    private var question: XCUIElement { Self.springboard.alerts.firstMatch }

    /// From a button of the app to the system's question. Behind it the form still shows, locked; from the
    /// panel (`form: false`) the panel.
    func askForPage(_ id: String, form: Bool = true, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await tap(id, file: file, line: line)
        try await need("the system does not ask before the window") {
            question.exists && question.buttons["Continue"].exists
        }
        XCTAssertEqual(element("login.browser").exists, form, "the form behind the question", file: file, line: line)
        XCTAssertEqual(element("browser.title").exists, !form, "the panel behind the question", file: file, line: line)
        let other = button(!form ? "browser.again" : id == "login.browser" ? "login.service.saml" : "login.browser")
        XCTAssertFalse(other.isEnabled, "another way in is on behind the question", file: file, line: line)
    }

    var isAsked: Bool { question.exists }

    /// Longer than the app needs to take a window for gone, some times over.
    func expectToStay(
        _ what: String, file: StaticString = #filePath, line: UInt = #line, _ holds: () -> Bool
    ) async throws {
        let went = try await wait(5) { !holds() }
        XCTAssertFalse(went, "\(what) went away by itself", file: file, line: line)
    }

    func answerQuestion(_ words: String) async throws {
        let button = question.buttons[words].firstMatch
        // It takes no tap while it is still coming.
        for _ in 0..<5 where button.exists {
            button.tap()
            _ = try await wait(2) { !button.exists }
        }
        try await need("the system's question stays", timeout: 1) { !question.exists }
    }

    // The page

    static let closeOfPage = "Close"

    /// The cross in the bar of the window. By its identifier: "Close" is also the label of buttons of the app.
    private var cross: XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == %@", Self.closeOfPage)).firstMatch
    }

    var isPageOpen: Bool { cross.exists || app.webViews.firstMatch.exists }

    private func link(_ link: PageLink) -> XCUIElement { app.webViews.links[link.rawValue].firstMatch }

    /// "Continue", and the page with its links is there. The first one of a simulator takes longest.
    func openPage() async throws {
        try await answerQuestion("Continue")
        let began = Date()
        let shows = try await wait(60) { link(.signIn).exists }
        let took = Date().timeIntervalSince(began)
        if !shows {
            try note("page", "no link after 60 s", "the window is \(isPageOpen ? "open" : "not there")")
        } else if took > 15 {
            try note("page", "came after \(Int(took)) s")
        }
        try await need("the page does not come", timeout: 0) { shows }
    }

    func tapPage(_ words: PageLink) async throws {
        let link = link(words)
        try await need("the page's link takes no tap") { link.exists && link.isHittable }
        link.tap()
    }

    /// The server signs the browser in, and the page stays without a link to the app.
    func needWelcome() async throws {
        try await need("the page does not say Welcome") { app.webViews.staticTexts["Welcome"].exists }
    }

    func needNoLinks() async throws {
        try await need("the page still has its links") { !link(.signIn).exists }
    }

    /// By the person, with the cross of its bar.
    func closePage() async throws {
        try await need("the window has no cross") { cross.exists && cross.isHittable }
        cross.tap()
        // The system's window can lose a tap while it still slides in.
        if try await !wait(5, { !isPageOpen }) { cross.tap() }
        try await needNoPage()
    }

    func needNoPage() async throws {
        try await need("the window stays") { !isPageOpen }
    }

    // What follows

    /// Back at the form, which works again, with nobody signed in; `error`: its sentence, else it has none.
    func expectForm(
        after what: String, error: String? = nil, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await needNoPage()
        try await need("no form that works after \(what)") {
            button("login.browser").exists && button("login.browser").isEnabled
        }
        if let error {
            try await need(element("login.error"), "login.error")
            XCTAssertEqual(element("login.error").label, error, file: file, line: line)
        }
        try await expectEmptyForm(after: what, file: file, line: line)
        // The second of the wait for a keyboard has passed.
        XCTAssertEqual(element("login.error").exists, error != nil, "an error after \(what)", file: file, line: line)
        for id in ["browser.title", "confirm.title", "rooms.title", "login.notice"] {
            XCTAssertFalse(element(id).exists, "\(id) after \(what)", file: file, line: line)
        }
    }

    /// The panel of a flagged SAML sign-in that has not come back.
    func expectPanel(after what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await needNoPage()
        try await need("no panel that works after \(what)") {
            button("browser.continue").exists && button("browser.continue").isEnabled
        }
        XCTAssertEqual(
            element("browser.title").label, try words("mobile.login.pending_title"), file: file, line: line)
        XCTAssertEqual(
            element("browser.text").label, try words("login.saml_browser_hint"), file: file, line: line)
        XCTAssertTrue(button("browser.again").isEnabled, "\"Open again\" is off", file: file, line: line)
        XCTAssertTrue(button("browser.cancel").isEnabled, "\"Cancel\" is off", file: file, line: line)
        XCTAssertFalse(element("browser.error").exists, "an error after \(what)", file: file, line: line)
        XCTAssertFalse(element("login.browser").exists, "the form beside the panel", file: file, line: line)
        XCTAssertFalse(element("rooms.title").exists, "signed in after \(what)", file: file, line: line)
    }

    /// The question whose account it is: "Sign in" is off when it comes, "Cancel" works.
    func expectConfirmation(
        _ server: Mock.Server, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let accept = button("confirm.accept")
        var missing = Date()
        var isOn = false
        try await need("no confirmation", timeout: 60) {
            let look = Date()
            guard accept.exists else {
                missing = look
                return false
            }
            isOn = accept.isEnabled
            return true
        }
        let late = Date().timeIntervalSince(missing)
        XCTAssertTrue(button("confirm.refuse").isEnabled, "\"Cancel\" is off", file: file, line: line)
        // It rests for a second: only a look that came sooner tells of a button that was never off.
        if isOn, late < 1 {
            XCTFail("\"Sign in\" is on at once", file: file, line: line)
        } else if isOn {
            try note("confirmation", "first seen \(late) s after the last look without it: \"Sign in\" was on")
        }
        XCTAssertEqual(
            element("confirm.title").label, try words("deeplink.confirm_title"), file: file, line: line)
        XCTAssertEqual(
            element("confirm.user").label, try words("mobile.confirm.username", ["username": Mock.userName]),
            file: file, line: line)
        XCTAssertEqual(
            element("confirm.name").label, try words("deeplink.confirm_display_name", ["name": Mock.person]),
            file: file, line: line)
        XCTAssertEqual(
            element("confirm.server").label, try words("mobile.confirm.server", ["server": server.address]),
            file: file, line: line)
        for id in ["login.browser", "browser.title", "rooms.title"] {
            XCTAssertFalse(element(id).exists, "\(id) beside the confirmation", file: file, line: line)
        }
        try await needNoPage()
    }

    /// "Sign in" wakes up without a touch, and signs in.
    func accept() async throws {
        try await need("\"Sign in\" does not wake up", timeout: 10) { button("confirm.accept").isEnabled }
        try await tap("confirm.accept")
        try await expectHome(titled: Mock.demoName)
    }

    // Links from outside

    /// As from another app. No link of a walk holds a token.
    func open(link: String) throws {
        guard let url = URL(string: link) else { throw Missing(what: "a link that is none") }
        XCUIDevice.shared.system.open(url)
    }

    /// "Add a workspace" with the address of a server that nobody added.
    func openUnknownServer(file: StaticString = #filePath, line: UInt = #line) async throws {
        let address = "https://workspace.example"
        try open(link: "rocketchat://room?host=\(address)&rid=GENERAL&path=channel/general")
        try await need(element("addServer.notice"), "addServer.notice")
        XCTAssertEqual(
            element("addServer.notice").label, try words("mobile.add_server.link_notice", ["server": address]),
            file: file, line: line)
        XCTAssertEqual(element("addServer.address").value as? String, address, file: file, line: line)
        XCTAssertTrue(button("addServer.connect").isEnabled, "Connect is off", file: file, line: line)
        XCTAssertFalse(element("addServer.found").exists, "it was asked by itself", file: file, line: line)
    }

    /// The alert about another address of `server`.
    func openOtherAddress(_ server: Mock.Server, file: StaticString = #filePath, line: UInt = #line) async throws {
        let address = "http://127.0.0.1:1"
        try open(link: "rocketchat://room?host=\(address)&rid=GENERAL&path=channel/general")
        try await needAlert("deeplink.other_origin_title")
        let body = try words("deeplink.other_origin_body", ["link": address, "server": server.address])
        XCTAssertTrue(app.alerts.staticTexts[body].exists, "the alert says something else", file: file, line: line)
    }
}
