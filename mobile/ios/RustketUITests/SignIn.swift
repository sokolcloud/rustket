import XCTest

/// The steps of the sign-in's walks. What is typed stands in no message: a failure names the field.
extension Walk {
    // Getting there

    /// From a fresh start to the sign-in of a new server with the content of `scene`; not `form`: a server
    /// that takes no password.
    func addWorkspace(_ scene: String, state: String? = nil, form: Bool = true) async throws -> Mock.Server {
        let server = try await mock.start(scene: scene)
        launch(state: state ?? Self.freshState())
        try await need(button("terms.agree"), "terms.agree")
        // With momentum: the largest text makes the terms long, and passes 1 and 3 walk through them.
        for _ in 0..<8 where !isShown(button("terms.agree")) { app.swipeUp(velocity: 6000) }
        // A finger that comes down on a page still running only stops it.
        try await restingFrame(of: button("terms.agree"), "terms.agree")
        try await tap("terms.agree")
        try await add(server, form: form)
        return server
    }

    /// From "Add a workspace" to its sign-in.
    func add(_ server: Mock.Server, form: Bool = true) async throws {
        try await type(server.address)
        try await connectToMock()
        try await tap("addServer.add")
        try await expectSignIn(server.address, form: form)
    }

    // The fields

    func isEmpty(_ id: String) -> Bool {
        let value = element(id).value as? String ?? ""
        return value.isEmpty || value == element(id).placeholderValue
    }

    /// Types into an empty field; leaves the keyboard open.
    func fill(_ id: String, _ typed: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let field = element(id)
        try await need(field, id)
        try await need("\(id) takes nothing") { field.isEnabled }
        XCTAssertTrue(isEmpty(id), "\(id) is not empty", file: file, line: line)
        XCTAssertTrue(reach(field), "\(id) cannot be reached by scrolling", file: file, line: line)
        try await openKeyboard(field, id)
        typedInto = id
        let isSecure = field.elementType == .secureTextField
        for attempt in 1...3 {
            if isSecure { try await needKeys(of: typed) }
            field.typeText(typed)
            let holds = try await wait(5) {
                let value = field.value as? String
                return isSecure ? value?.count == typed.count : value == typed
            }
            if holds { return }
            try note("typing", "attempt \(attempt): \(id) does not hold what was typed")
            try await clear(field)
        }
        try await need("\(id) does not hold what was typed", timeout: 0) { false }
    }

    /// A field for a password opens the keyboard of the app's language or the one used last, and what that one
    /// lacks is dropped: on to the next keyboard, as a person does.
    func needKeys(of typed: String) async throws {
        guard let letter = typed.first(where: \.isLetter) else { return }
        let keys = app.keys.matching(NSPredicate(format: "label ==[c] %@", String(letter)))
        // It opens with its letters a moment after its frame is there.
        try await need("no keyboard with letters") { app.keys.count > 20 }
        for _ in 0..<4 where !keys.firstMatch.exists {
            let next = app.buttons.matching(
                NSPredicate(format: "label IN %@", ["Next keyboard", "Следующая клавиатура", "แป้นพิมพ์ถัดไป"]))
            try await need(next.firstMatch, "next keyboard")
            next.firstMatch.tap()
            _ = try await wait(3) { keys.firstMatch.exists }
        }
    }

    func fillForm(password: String) async throws {
        if isEmpty("login.user") { try await fill("login.user", Mock.userName) }
        try await fill("login.password", password)
    }

    func signIn(password: String = Mock.password) async throws {
        try await fillForm(password: password)
        try await tap("login.submit")
    }

    func submitCode(_ code: String) async throws {
        try await fill("code.field", code)
        try await tap("code.submit")
    }

    // What shows

    /// The form with nothing typed: "Sign in" is off, and nobody opens the keyboard.
    func expectEmptyForm(
        after what: String, user: Bool = false, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await need(element("login.password"), "login.password")
        try await expectNoKeyboard(after: what, file: file, line: line)
        XCTAssertEqual(isEmpty("login.user"), !user, "the user name after \(what)", file: file, line: line)
        XCTAssertTrue(isEmpty("login.password"), "the password is still there after \(what)", file: file, line: line)
        XCTAssertFalse(button("login.submit").isEnabled, "Sign in is on after \(what)", file: file, line: line)
        XCTAssertFalse(element("workspace.memory").exists, "the keychain is not used", file: file, line: line)
    }

    /// The prompt for a code, or the password again, with nothing typed.
    func expectEmptyPrompt(after what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await need(element("code.field"), "code.field")
        XCTAssertEqual(element("code.title").label, try words("login.tfa_title"), file: file, line: line)
        try await expectNoKeyboard(after: what, file: file, line: line)
        XCTAssertTrue(isEmpty("code.field"), "the code is still there after \(what)", file: file, line: line)
        XCTAssertFalse(button("code.submit").isEnabled, "Verify is on after \(what)", file: file, line: line)
        XCTAssertFalse(element("login.password").exists, "the form beside the code", file: file, line: line)
    }

    /// The refusal of the form's or the prompt's field: its sentence, and the field is empty.
    func expectRefused(
        _ panel: String, _ key: String, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let error = element("\(panel).error")
        try await need(error, "\(panel).error")
        XCTAssertEqual(error.label, try words(key), file: file, line: line)
        if panel == "login" {
            try await expectEmptyForm(after: "the refusal", user: true, file: file, line: line)
        } else {
            try await expectEmptyPrompt(after: "the refusal", file: file, line: line)
        }
    }

    /// Signed in: the rooms of the workspace, `titled` with its name, or its address when another has the
    /// name; then "My account", which stays open. Also when it was open already.
    func expectHome(titled title: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let rooms = try roomsTitle(title)
        try await need("the workspace does not show") {
            element("rooms.title").exists && element("rooms.title").label == rooms
                || element("workspace.name").exists && element("workspace.name").label == title
        }
        try await refuseSaving()
        if !element("home.user").exists { try await openAccount() }
        XCTAssertEqual(element("workspace.name").label, title, file: file, line: line)
        XCTAssertEqual(
            element("home.user").label, try words("mobile.home.signed_in_as", ["user": Mock.person]),
            file: file, line: line)
        XCTAssertFalse(element("login.title").exists, "the sign-in still shows", file: file, line: line)
    }

    func needOnline() async throws {
        let online = try words("mobile.connection.online")
        let loaded = try words("mobile.sync.idle")
        try await need("the workspace is not online") {
            element("home.connection").exists && element("home.connection").label == online
                && element("home.sync").exists && element("home.sync").label == loaded
        }
    }

    /// The button of the system's question about saving a password, wherever it may stand.
    private var notNow: [(String, XCUIElement)] {
        [("the app", app), ("springboard", Self.springboard)].map { ($0, $1.buttons["Not Now"].firstMatch) }
    }

    func expectNoSaving(file: StaticString = #filePath, line: UInt = #line) async throws {
        let asked = try await wait(5) { notNow.contains { $0.1.exists } }
        XCTAssertFalse(asked, "the system asks whether to save the password", file: file, line: line)
    }

    /// The system may ask whether to save a password. iOS 27 does when a form goes away with one in it,
    /// a moment later.
    func refuseSaving(within timeout: TimeInterval = 0) async throws {
        for (name, notNow) in notNow {
            guard try await wait(name == "the app" ? timeout : 0, { notNow.exists }) else { continue }
            try note("saving", "the system asked to save the password", name)
            // It takes no tap while it is still coming.
            for _ in 0..<5 where notNow.exists {
                notNow.tap()
                _ = try await wait(2) { !notNow.exists }
            }
            try await need("the question about the password stays", timeout: 1) { !notNow.exists }
        }
    }

    // The menu and the questions

    func openMenu() async throws {
        try await tap("workspaces.menu")
        let line = try item("rail.add_server")
        for _ in 0..<5 where leftPassword {
            if try await wait(3, { line.exists }) { break }
            try await refuseSaving()
            if !line.exists { try await tap("workspaces.menu") }
        }
        try await need(line, "line to add a workspace")
    }

    /// A line of the open menu by its words, in the pass's language: the system drops the identifiers.
    func item(_ key: String) throws -> XCUIElement { app.collectionViews.buttons[try words(key)].firstMatch }

    /// The line of the open menu for `key`, tapped.
    func pick(_ key: String) async throws {
        try item(key).tap()
        try await needNoMenu()
    }

    func needNoMenu() async throws {
        let last = try item("rail.add_server")
        try await need("the menu stays") { !last.exists }
    }

    /// The line of a workspace in the open menu.
    func line(_ server: Mock.Server) -> XCUIElement {
        app.collectionViews.buttons.matching(NSPredicate(format: "label CONTAINS %@", server.address)).firstMatch
    }

    /// `typed`: a password is left in the form.
    func choose(_ server: Mock.Server, typed: Bool = false) async throws {
        try await openMenu()
        try await need(line(server), "line of the workspace")
        line(server).tap()
        try await needNoMenu()
        if typed { leftPassword = true }
        try await refuseSaving(within: typed ? 5 : 0)
    }

    /// A button of the alert by its words. It stands over the screen: nothing to scroll.
    func answer(_ key: String) async throws {
        let button = app.alerts.buttons[try words(key)].firstMatch
        try await need(button, "button \(key)")
        // The yes of some questions works only after a moment.
        try await need("button \(key) is off") { button.isEnabled }
        // These look as if they did, and a tap that comes too early leaves everything as it was.
        if ["e2e.sign_out_anyway", "e2e.remove_anyway", "app.remove_confirm"].contains(key) {
            try await Task.sleep(for: .seconds(1))
        }
        button.tap()
    }

    func needAlert(_ key: String, _ arguments: [String: String] = [:]) async throws {
        let title = try words(key, arguments)
        try await need("no alert \(key)") { app.alerts.firstMatch.exists && app.alerts.firstMatch.label == title }
    }

    func needNoAlert() async throws {
        try await need("the alert stays") { !app.alerts.firstMatch.exists }
    }

    // Messages

    func expectMessage(
        _ key: String, since asked: Date? = nil, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let said = try await needMessage("no message.text", since: asked)
        XCTAssertEqual(said, try words(key), file: file, line: line)
    }

    /// The words of the one on screen, by the look that has found it: a later one may find nothing. `asked`: before the
    /// deed that brings it.
    @discardableResult
    func needMessage(_ what: String, since asked: Date? = nil) async throws -> String {
        let message = element("message.text")
        var (before, said): (Date?, String?) = (nil, nil)
        try await need(what) {
            let now = Date()
            said = message.exists ? (try? message.snapshot())?.label : nil
            if said == nil { before = now }
            return said != nil
        }
        (sawMessage, messageAsked) = (before, asked)
        return said ?? ""
    }

    /// The message on screen is no older than this. Nil: nobody knows.
    private var mostAge: TimeInterval? { (sawMessage ?? messageAsked).map { Date().timeIntervalSince($0) } }

    /// Nobody touches it: it goes after 10 seconds, without VoiceOver.
    func needMessageToGo() async throws {
        try await need("the message does not go by itself") { !element("message.text").exists }
    }

    func closeMessage(file: StaticString = #filePath, line: UInt = #line) async throws {
        guard try await tapMessage("message.close", file: file, line: line) else { return }
        let closed = try await wait(3) { !element("message.text").exists }
        let age = mostAge
        XCTAssertTrue(closed, "Close does not close the message", file: file, line: line)
        if closed, age.map({ $0 > 9 }) ?? true {
            try note("message.close", "too slow", "the message has gone, by the tap or by itself")
        }
    }

    /// A finger on a button of the message. False: it had gone by itself, as it does after 10 seconds, and a picture of
    /// it can take as long on a slow machine. One that may go under the finger is left to go. By the button's place:
    /// where XCTest's own `tap()` finds no button the test is over, also where that failure is expected.
    func tapMessage(_ id: String, file: StaticString = #filePath, line: UInt = #line) async throws -> Bool {
        let message = element("message.text")
        let before = fingers.count
        for _ in 1...3 {
            drawMessage(to: id)
            if let sawMessage, Date().timeIntervalSince(sawMessage) > 7 { _ = try await wait(5) { !message.exists } }
            let looked = Date()
            guard let place = Self.place(button(id)) else {
                XCTAssertFalse(message.exists, "the message has no \(id)", file: file, line: line)
                try noteGone(id, file: file, line: line)
                return false
            }
            tapWindow(at: place.center)
            // The finger may have come to what lies under the message: what fails next has its reason here.
            let took = Date().timeIntervalSince(looked)
            if took > 1 { try note(id, "slow tap", "\(Int(took)) s after the look for its place") }
            if try await wait(10, { fingers.count > before }) { return true }
            try note(id, "lost tap", "no finger came down in the app")
        }
        throw stuck("no tap on \(id) comes to the app")
    }

    /// At the largest text a long message scrolls, and its buttons lie below.
    private func drawMessage(to id: String) {
        let card = app.scrollViews.containing(.any, identifier: "message.text").firstMatch
        for _ in 1...5 {
            guard let seen = Self.place(card), let place = Self.place(button(id)), !seen.contains(place.center) else {
                return
            }
            drag(by: max(seen.midY - place.midY, -seen.height * 0.8), in: seen)
        }
    }

    /// The message that was there is not there any more, which is right only after its 10 seconds.
    func noteGone(_ what: String, file: StaticString = #filePath, line: UInt = #line) throws {
        if let mostAge, mostAge < 9 { XCTFail("the message goes too early", file: file, line: line) }
        try note(what, "too slow", "the message had gone" + (mostAge == nil ? ", nobody knows after how long" : ""))
    }

    // Workspaces

    /// The code's prompt has the same words for every workspace.
    func needAddress(_ server: Mock.Server) async throws {
        try await need("another workspace shows") { element("login.address").value as? String == server.address }
    }

    /// The app has made its keys: the password that unlocks them waits.
    func needKeys(_ server: Mock.Server) async throws {
        for _ in 0..<200 {
            let sent = try await mock.requests(server)
            if sent.contains("/api/v1/e2e.setUserPublicAndPrivateKeys") { return }
            try await Task.sleep(nanoseconds: 200_000_000)
        }
        try await need("the app makes no keys", timeout: 0) { false }
    }

    // Pictures

    /// The field, 68 points high at the standard text size, grows with the text.
    func expectGrown(_ id: String, file: StaticString = #filePath, line: UInt = #line) {
        let least: CGFloat = pass.hasPrefix("6") ? 2 * 68 : 44
        let height = element(id).frame.height
        XCTAssertGreaterThanOrEqual(height, least, "\(id) does not grow with the text", file: file, line: line)
    }

    /// The keyboard opened by a tap on the user name. The largest text leaves room for its field alone.
    func shootSignInKeyboard(_ name: String) async throws {
        let field = element("login.user")
        reach(field)
        typedInto = nil
        try await openKeyboard(field, "login.user")
        try await expectAboveKeyboard(
            pass.hasPrefix("6") ? ["login.user"] : ["login.user", "login.password", "login.submit"])
        try await shoot(name)
    }

    /// Signs in as far as the prompt; `help`: its sentence, nil for none.
    func shootPrompt(
        _ name: String, help: String?, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await signIn()
        try await expectEmptyPrompt(after: "the password", file: file, line: line)
        XCTAssertEqual(
            element("code.help").exists ? element("code.help").label : nil, help, "the help", file: file, line: line)
        try await shoot(name, from: element("code.title"), to: button("code.cancel"))
    }
}
