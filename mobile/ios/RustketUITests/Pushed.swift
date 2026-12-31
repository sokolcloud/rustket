import XCTest

/// The steps of the walks of notifications. What the system shows is looked for in one snapshot of its home screen: a
/// query that finds nothing would tell its words in the failure.
extension Walk {
    // Getting there

    /// The app is installed anew, and the next starts have notifications, with this answer to the registration.
    func beginPushes(_ answer: Pushes.Answer = .token) async throws -> Pushes {
        let pushes = try Pushes(answer)
        try await pushes.installAgain()
        self.pushes = pushes
        return pushes
    }

    /// The system's question, over the rooms and in the language of the phone.
    func needPushQuestion() async throws {
        try await need("the system does not ask for the permission") {
            // The one about saving a password has two buttons as well.
            Self.springboard.alerts.firstMatch.exists && Self.springboard.alerts.buttons.count == 2
                && !Self.springboard.alerts.buttons["Not Now"].exists
        }
    }

    func answerPushQuestion(allow: Bool) async throws {
        try await needPushQuestion()
        // "Don't Allow", "Allow": by their place, since the first one's apostrophe is not the same everywhere.
        let button = Self.springboard.alerts.buttons.element(boundBy: allow ? 1 : 0)
        for _ in 0..<3 where button.exists {
            button.tap()
            if try await wait(5, { !Self.springboard.alerts.firstMatch.exists }) { return }
            try note("the question", "lost tap", "the system's alert still stands")
        }
        try await need("the system's question stays") { !Self.springboard.alerts.firstMatch.exists }
    }

    /// The environment of this walk also for an app that the system starts.
    func keepEnvironment() async throws { try await pushes?.keep(app.launchEnvironment) }

    // What the system shows

    /// The words of each notification on screen, as a banner or in Notification Center.
    var notifications: [(words: String, frame: CGRect)] {
        guard let snapshot = try? Self.springboard.snapshot() else { return [] }
        func all(_ element: any XCUIElementSnapshot) -> [(words: String, frame: CGRect)] {
            if element.identifier == "NotificationShortLookView" { return [(element.label, element.frame)] }
            return element.children.flatMap(all)
        }
        return all(snapshot)
    }

    /// Those of this app, by its name, which iOS writes large.
    var ours: [(words: String, frame: CGRect)] {
        notifications.filter { $0.words.lowercased().hasPrefix("rustket, ") }
    }

    /// One notification of ours with these words among its own.
    @discardableResult
    func needNotification(_ what: String, _ words: [String]) async throws -> CGRect {
        var frame = CGRect.null
        try await need("no notification: \(what)") {
            guard let one = ours.first(where: { one in words.allSatisfy(one.words.contains) }) else { return false }
            frame = one.frame
            return true
        }
        return frame
    }

    /// Its banner has come down and stands still, and is tapped.
    func openBanner(_ what: String, _ words: [String]) async throws {
        let before = pushes?.count("tapped") ?? 0
        for _ in 1...3 {
            var frame = try await needNotification(what, words)
            _ = try await wait(3) {
                let last = frame
                frame = ours.first?.frame ?? last
                return frame == last
            }
            tapScreen(at: CGPoint(x: frame.midX, y: frame.midY))
            if try await wait(20, { pushes?.count("tapped") ?? 0 > before }) { break }
            try note(what, "lost tap", "the app was told of none")
        }
        try await need("no tap on a notification comes to the app: \(what)", timeout: 5) {
            pushes?.count("tapped") == before + 1 && app.state == .runningForeground
        }
    }

    func tapScreen(at point: CGPoint) {
        Self.springboard.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: point.x, dy: point.y)).tap()
    }

    /// The parts of a notification: neither the app's name nor its time.
    func expectSays(
        _ what: String, _ lines: [String], file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await needNotification(what, lines)
        let words = ours.first { one in lines.allSatisfy(one.words.contains) }?.words ?? ""
        let rest = words.components(separatedBy: ", ").dropFirst(2)
        XCTAssertTrue(Array(rest) == lines, "\(what): it does not say these lines alone", file: file, line: line)
    }

    func needNoBanner() async throws {
        try await need("the banner stays") { notifications.isEmpty }
    }

    /// The app has heard of `count` more notifications in front, which it did not show, and the system shows none.
    func expectSilent(
        _ what: String, after before: Int, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await need("no notification came to the app: \(what)") {
            pushes?.count("arrived silent") == before + 1
        }
        let came = try await wait(4) { !notifications.isEmpty }
        XCTAssertFalse(came, "\(what): the system shows it", file: file, line: line)
    }

    // The home screen

    func goHome() async throws {
        XCUIDevice.shared.press(.home)
        try await need("the app does not go to the background") { app.state != .runningForeground }
        try await need("no home screen") { icon.exists && icon.isHittable }
    }

    private var icon: XCUIElement { Self.springboard.icons["Rustket"].firstMatch }

    /// What the icon shows: "3 new items" in the tree.
    var iconNumber: Int {
        let value = icon.exists ? icon.value as? String ?? "" : ""
        return Int(value.filter(\.isNumber)) ?? 0
    }

    func needIconNumber(_ number: Int) async throws {
        try await need("the icon has not the number \(number) but \(iconNumber)") { iconNumber == number }
    }

    /// Pulled down over the home screen.
    func openCenter() async throws {
        for _ in 1...3 {
            pullDown(at: 0.3, to: 0.95)
            if try await wait(5, { !icon.isHittable }) { return }
            try note("Notification Center", "lost drag", "the home screen still shows")
        }
        try await need("Notification Center does not open", timeout: 0) { false }
    }

    func closeCenter() async throws {
        for _ in 1...3 {
            pushUp()
            if try await wait(5, { icon.isHittable }) { return }
            try note("Notification Center", "lost drag", "it still stands there")
        }
        try await need("Notification Center stays", timeout: 0) { false }
    }

    /// Notification Center over the home screen has some of ours, or none; it is closed again.
    func expectCenter(
        _ what: String, holdsOurs: Bool, picture: String? = nil, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await openCenter()
        if holdsOurs {
            try await need("Notification Center has nothing of the app: \(what)") { !ours.isEmpty }
        } else {
            let some = try await wait(4) { !ours.isEmpty }
            XCTAssertFalse(some, "\(what): Notification Center has something of the app", file: file, line: line)
        }
        if let picture { try await shootSystem(picture) }
        try await closeCenter()
    }

    // The section in "My account"

    /// Each account's lines, as they are read.
    var pushAccounts: [String] {
        guard let snapshot = try? app.snapshot() else { return [] }
        func all(_ element: any XCUIElementSnapshot) -> [String] {
            (element.identifier.hasPrefix("push.account.") ? [element.label] : []) + element.children.flatMap(all)
        }
        return all(snapshot)
    }

    /// The account says the sentence `key`, and the switch is `on` or not.
    func needPushSection(
        on: Bool, _ key: String, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await needPushLines([(site, key)])
        let toggle = pushSwitch
        try await need("the switch does not turn") { toggle.value as? String == (on ? "1" : "0") }
        XCTAssertEqual(toggle.label, try words("mobile.push.switch"), "the switch's name", file: file, line: line)
        XCTAssertTrue(toggle.isEnabled, "the switch cannot be used", file: file, line: line)
        let size = toggle.frame.size
        XCTAssertGreaterThanOrEqual(
            min(size.width, size.height), 43.99, "the switch is \(size)", file: file, line: line)
    }

    /// The accounts in their order, each read as its name and what it says.
    func needPushLines(_ accounts: [(name: String, key: String)]) async throws {
        let lines = try accounts.map { [$0.name, try words($0.key)] }
        try await need("the section does not say \(accounts.map(\.key))") {
            let shown = pushAccounts
            return shown.count == lines.count
                && zip(shown, lines).allSatisfy { shown, line in shown == line.joined(separator: ", ") }
        }
    }

    /// The server knows so many phones.
    func needPushRecords(_ server: Mock.Server, _ count: Int) async throws {
        for _ in 0..<200 {
            if try await mock.pushRecords(server).count == count { return }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        try await need("the server does not know \(count) phones", timeout: 0) { false }
    }

    /// By ear its whole row is the switch, but a finger has to hit the switch itself, of which the tree has no place: at
    /// the row's end, at the largest text below the words. One tap that comes to the app, as `touch`.
    func touchPushSwitch() async throws {
        XCTAssertTrue(reach(pushSwitch), "the switch cannot be reached by scrolling")
        let frame = try await restingFrame(of: pushSwitch, "push.switch")
        // The switch is 28 points high, 12 over the row's end there, and about 60 wide.
        let place =
            isLargest
            ? CGPoint(x: frame.minX + 46, y: frame.maxY - 26) : CGPoint(x: frame.maxX - 46, y: frame.midY)
        let before = fingers.count
        for _ in 1...3 {
            tapScreen(at: place)
            if try await wait(10, { fingers.count > before }) { return }
            try note("push.switch", "lost tap", "no finger came down in the app")
        }
        try await need("no tap on push.switch comes to the app", timeout: 0) { false }
    }

    var pushSwitch: XCUIElement { app.switches["push.switch"].firstMatch }

    /// The section from its switch to its last account.
    func shootPushes(_ name: String) async throws {
        let last = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH %@", "push.account."))
        try await shoot(name, from: pushSwitch, to: last.element(boundBy: max(last.count - 1, 0)))
    }
}
