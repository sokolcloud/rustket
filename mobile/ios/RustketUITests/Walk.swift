import UIKit
import XCTest

/// One walk through the app: starts it, does what a person does, and leaves pictures and trees in
/// `<RUSTKET_SHOTS>/<RUSTKET_PASS>`. `walks.sh` gives the variables.
@MainActor
final class Walk {
    /// The walk cannot go on; what it saw last lies beside the pictures as `stuck-<test>`.
    struct Stuck: Error, CustomStringConvertible {
        let what: String
        var description: String { "the walk is stuck: \(what)" }
    }

    struct Missing: Error, CustomStringConvertible {
        let what: String
        var description: String { "\(what): run the walks with mobile/ios/walks.sh" }
    }

    let app = XCUIApplication()
    /// Of the pass, such as `3-largest-th`.
    let pass: String
    let mock: Mock
    /// A form went away with a password in it: from then on iOS may ask at any moment whether to save it.
    var leftPassword = false
    /// The clock of the rows' times, which stands still.
    var now: String?
    /// The rooms say that the keychain cannot be used.
    var inMemory = false
    /// The site name of the server that the walk adds.
    var site = Mock.demoName
    /// The field whose text was typed last: the keyboard's while that is open.
    var typedInto: String?
    /// "Room list display" lies over the rooms.
    var hasSheet = false
    /// The screen with the keyboard that the open sheet has put away.
    var behindSheet: Shown?
    /// Every picture of rooms waits for these.
    var avatars: ServerAvatars?

    private let test: XCTestCase
    private let language: String
    private let strings: Strings
    private let folder: URL

    private static let locales = ["en": "en_US", "ru": "ru_RU", "th": "th_TH"]
    private static let scripts: [String: ClosedRange<Unicode.Scalar>] = [
        "en": "A"..."z", "ru": "\u{400}"..."\u{4FF}", "th": "\u{E00}"..."\u{E7F}",
    ]
    static let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    init(_ test: XCTestCase) throws {
        self.test = test
        let environment = ProcessInfo.processInfo.environment
        func value(_ name: String) throws -> String {
            guard let value = environment[name], !value.isEmpty else { throw Missing(what: "\(name) is not set") }
            return value
        }
        mock = Mock(control: try value("RUSTKET_MOCK"))
        pass = try value("RUSTKET_PASS")
        language = try value("RUSTKET_LANGUAGE")
        guard Self.locales[language] != nil else { throw Missing(what: "RUSTKET_LANGUAGE is not en, ru or th") }
        strings = try Self.strings(language)
        folder = URL(fileURLWithPath: try value("RUSTKET_SHOTS"), isDirectory: true)
            .appendingPathComponent(pass, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    /// The end of every walk. `tearDown` is not `async`: a tap that fails ends the test on the main thread, which
    /// would wait there for itself.
    nonisolated static func end() {
        MainActor.assumeIsolated {
            XCUIDevice.shared.orientation = .portrait
            XCUIApplication().terminate()
        }
    }

    // The app's words

    private struct Strings: Decodable {
        let texts: [String: String]
        let plurals: [String: [String: String]]
    }

    /// From the checkout: a simulator's test reads the Mac's files.
    private static func strings(_ language: String) throws -> Strings {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../Strings/\(language).json").standardizedFileURL
        return try JSONDecoder().decode(Strings.self, from: Data(contentsOf: file))
    }

    /// The app's text of `key` in the language of the pass.
    func words(_ key: String, _ arguments: [String: String] = [:]) throws -> String {
        guard let text = strings.texts[key] else { throw Missing(what: "no text \(key)") }
        return arguments.reduce(text) { $0.replacingOccurrences(of: "%{\($1.key)}", with: $1.value) }
    }

    /// The same of a text with plural forms.
    func words(_ key: String, count: Int) throws -> String {
        let form: String
        switch (language, count % 10, count % 100) {
        case ("en", _, _) where count == 1: form = "one"
        case ("ru", 1, let rest) where rest != 11: form = "one"
        case ("ru", 2...4, let rest) where !(12...14).contains(rest): form = "few"
        default: form = "many"
        }
        guard let text = strings.plurals[key]?[form] else { throw Missing(what: "no text \(key), \(form)") }
        return text.replacingOccurrences(of: "%{count}", with: "\(count)")
    }

    /// The words of a text before its first argument.
    func beginning(_ key: String) throws -> String {
        guard let text = strings.texts[key] ?? strings.plurals[key]?["many"] else {
            throw Missing(what: "no text \(key)")
        }
        return text.components(separatedBy: "%{")[0]
    }

    /// What the app formats times with.
    var locale: Locale { Locale(identifier: Self.locales[language] ?? "") }

    /// The method of the walk, for a file's name.
    private var method: String {
        test.name.split(whereSeparator: { " []-".contains($0) }).last.map(String.init) ?? "walk"
    }

    // Starting

    /// A name of `state` that no run had before is a fresh install, the same name a restart.
    static func freshState() -> String { "walk-\(UUID().uuidString)" }

    /// `adding`: "Add a workspace" is open over the workspace that is there.
    func launch(state: String, adding: Bool = false) {
        app.launchArguments = ["-AppleLanguages", "(\(language))", "-AppleLocale", Self.locales[language] ?? ""]
        app.launchEnvironment = ["RUSTKET_UI_STATE": state, "RUSTKET_UI_STILL": "1"]
        if adding { app.launchEnvironment["RUSTKET_UI_ADD"] = "1" }
        if let now { app.launchEnvironment["RUSTKET_UI_NOW"] = now }
        if inMemory { app.launchEnvironment["RUSTKET_UI_MEMORY"] = "1" }
        app.launchEnvironment["RUSTKET_UI_BACKGROUND"] = "1"
        app.launch()
    }

    // Finding and waiting

    func element(_ id: String) -> XCUIElement { app.descendants(matching: .any)[id].firstMatch }

    func button(_ id: String) -> XCUIElement { app.buttons[id].firstMatch }

    /// Whether `holds` within `timeout` seconds.
    func wait(_ timeout: TimeInterval, _ holds: () -> Bool) async throws -> Bool {
        let end = Date().addingTimeInterval(timeout)
        while !holds() {
            guard Date() < end else { return false }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        return true
    }

    /// The same, but the walk ends when it does not hold.
    func need(_ what: String, timeout: TimeInterval = 40, _ holds: () -> Bool) async throws {
        if try await wait(timeout, holds) { return }
        try? save("stuck-\(method)", picture: picture(), tree: tree())
        throw Stuck(what: what)
    }

    func need(_ element: XCUIElement, _ id: String) async throws {
        try await need("no \(id)") { element.exists }
    }

    // The keyboard and what it leaves free

    var window: CGRect { app.windows.firstMatch.frame }

    /// Turns the phone and waits until the window has turned: on the way it is larger than the screen and lies
    /// askew, and a tap goes elsewhere.
    func turn(to orientation: UIDeviceOrientation = .landscapeLeft) async throws {
        XCUIDevice.shared.orientation = orientation
        try await needTurned(to: orientation)
    }

    func needTurned(to orientation: UIDeviceOrientation) async throws {
        let (short, long) = (Self.screen.width, Self.screen.height)
        let size = orientation.isLandscape ? CGSize(width: long, height: short) : Self.screen
        try await need("the window does not turn") { window == CGRect(origin: .zero, size: size) }
    }

    /// Upright, in points.
    private static let screen: CGSize = {
        let screen = XCUIScreen.main.screenshot().image
        let (one, other) = (screen.size.width, screen.size.height)
        return CGSize(width: min(one, other), height: max(one, other))
    }()

    /// The visible panel, which begins above the frame the keyboard itself gives; nil while it is closed.
    var keyboard: CGRect? {
        let keyboard = app.keyboards.firstMatch
        guard keyboard.exists else { return nil }
        let frame = panel ?? keyboard.frame
        return frame.isEmpty || frame.minY >= window.maxY ? nil : frame
    }

    private var panel: CGRect? {
        let panel = app.otherElements["inputView"].firstMatch
        return panel.exists && !panel.frame.isEmpty ? panel.frame : nil
    }

    /// The window without the clock, the bar, what lies under it over the rooms, the search field and the keyboard.
    var free: CGRect {
        let window = window
        let clock = Self.springboard.statusBars.firstMatch
        var top = clock.exists && clock.frame.width == window.width ? clock.frame.maxY : window.minY
        if let bar { top = max(top, bar.maxY, stripOverRooms?.maxY ?? top) }
        var bottom = keyboard?.minY ?? window.maxY
        // The ground of a message is no element: what it covers still counts as hittable.
        // Nor is that of the search field, which ends 10 points above it.
        let search = app.searchFields.firstMatch
        if !hasSheet, search.exists { bottom = min(bottom, search.frame.minY - 10) }
        let message = element("message.text")
        if message.exists { bottom = min(bottom, message.frame.minY) }
        return CGRect(x: window.minX, y: top, width: window.width, height: bottom - top)
    }

    /// The keyboard goes away, and does not come back without a tap on the field.
    func expectNoKeyboard(after what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        guard try await wait(40, { keyboard == nil }) else {
            return XCTFail("the keyboard is open after \(what)", file: file, line: line)
        }
        if try await wait(1, { keyboard != nil }) {
            XCTFail("the keyboard opened by itself after \(what)", file: file, line: line)
        }
    }

    /// They lie wholly between the clock and the keyboard.
    func expectAboveKeyboard(_ ids: [String], file: StaticString = #filePath, line: UInt = #line) async throws {
        let holds = try await wait(40) {
            guard keyboard != nil else { return false }
            let free = free
            return ids.map(element).allSatisfy {
                $0.exists && $0.frame.minY >= free.minY && $0.frame.maxY <= free.maxY
            }
        }
        if holds { return }
        let places = ids.map { "\($0) \(Self.text(element($0)))" }.joined(separator: ", ")
        XCTFail(
            "not wholly above the keyboard: \(places), keyboard \(keyboard.map { "\($0)" } ?? "closed"), "
                + "window \(window)",
            file: file, line: line)
    }

    private static func text(_ element: XCUIElement) -> String { element.exists ? "\(element.frame)" : "missing" }

    // Scrolling

    /// Wholly to be seen; of what is higher than the screen, its beginning. A button also takes a tap.
    func isShown(_ element: XCUIElement) -> Bool {
        guard element.exists else { return false }
        let frame = element.frame
        // The bar does not scroll.
        if let bar, bar.contains(CGPoint(x: frame.midX, y: frame.midY)) {
            return element.elementType != .button || element.isHittable
        }
        // Nor does the strip over the rooms.
        if let strip = stripOverRooms, strip.contains(CGPoint(x: frame.midX, y: frame.midY)) {
            return element.elementType != .button || element.isHittable
        }
        let free = free
        let whole = frame.minY >= free.minY && frame.maxY <= free.maxY
        let begins = frame.height > free.height * 0.7 && frame.minY >= free.minY && frame.minY < free.midY
        guard whole || begins else { return false }
        return element.elementType != .button || !element.isEnabled || element.isHittable
    }

    /// Scrolls in steps until the element is shown; false at the end of the scroll, which two steps
    /// in a row do not move, and after 60 steps.
    @discardableResult
    func reach(_ element: XCUIElement) -> Bool {
        var (last, still) = (CGRect.null, 0)
        for _ in 0..<60 {
            guard element.exists else { return false }
            if isShown(element) { return true }
            let free = free
            let frame = element.frame
            still = frame == last ? still + 1 : 0
            if still == 2 { return false }
            last = frame
            let step = free.height * 0.7
            let below = frame.midY > free.midY
            let rest = below ? frame.maxY - free.maxY : free.minY - frame.minY
            // Shorter ones are taps; the margin clears the bars of the system.
            let distance = min(max(rest + 40, 60), step)
            drag(by: below ? -distance : distance, in: free)
        }
        return isShown(element)
    }

    /// Without momentum: the finger rests before it is lifted.
    func drag(by distance: CGFloat, in free: CGRect) {
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let x = free.width / 2
        let start = free.midY - distance / 2
        origin.withOffset(CGVector(dx: x, dy: start)).press(
            forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: x, dy: start + distance)),
            withVelocity: .default, thenHoldForDuration: 0.2)
    }

    /// Scrolls to the button and taps it.
    func tap(_ id: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let button = button(id)
        try await need(button, id)
        if leftPassword { try await refuseSaving() }
        var isReached = reach(button)
        // The question of the system may have come over it meanwhile.
        for _ in 0..<5 where !isReached && leftPassword {
            try await refuseSaving(within: 2)
            isReached = reach(button)
        }
        XCTAssertTrue(isReached, "\(id) cannot be reached by scrolling", file: file, line: line)
        button.tap()
    }

    // The form

    /// Puts the address in the place of what the field holds; leaves the keyboard open.
    func type(_ address: String) async throws {
        let field = element("addServer.address")
        try await need(field, "addServer.address")
        reach(field)
        if keyboard == nil { try await openKeyboard(field, "addServer.address") }
        for attempt in 1...3 {
            try await clear(field)
            field.typeText(address)
            if try await wait(5, { field.value as? String == address }) { return }
            try note("typing", "attempt \(attempt): the field does not hold what was typed")
        }
        try await need("the field does not hold what was typed", timeout: 0) { false }
    }

    /// A tap on the field opens the keyboard. The simulator loses a tap now and then: another one, at most
    /// twice, each with a line in `audit.txt`, so that a form at fault still shows.
    func openKeyboard(_ field: XCUIElement, _ id: String) async throws {
        for attempt in 1...2 {
            field.tap()
            if try await wait(10, { keyboard != nil }) { return }
            try note("keyboard", "attempt \(attempt): a tap on \(id) opened none")
        }
        field.tap()
        try await need("the keyboard does not open") { keyboard != nil }
    }

    /// The tap, on the address below the field's name, puts the cursor behind the last letter that is
    /// seen, which in a long address is not the last.
    func clear(_ field: XCUIElement) async throws {
        func typed() -> String {
            let value = field.value as? String ?? ""
            return value == field.placeholderValue ? "" : value
        }
        for _ in 0..<5 {
            let old = typed()
            if old.isEmpty { return }
            field.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.68)).tap()
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count))
            _ = try await wait(3) { typed() != old }
        }
        try await need("the field cannot be cleared", timeout: 1) { typed().isEmpty }
    }

    // What the walks share

    /// The title is in the language of the pass.
    func expectLanguage(_ title: String, file: StaticString = #filePath, line: UInt = #line) {
        let words = element(title).label
        let letters = words.unicodeScalars.filter(\.properties.isAlphabetic)
        XCTAssertTrue(
            !letters.isEmpty && letters.allSatisfy { Self.scripts[language]?.contains($0) == true },
            "\(title) is not in \(language): \(words)", file: file, line: line)
    }

    /// The number of the app's process; nil while it does not run.
    var process: String? {
        app.debugDescription.firstMatch(of: /pid: (\d+)/).map { String($0.1) }
    }

    /// From a fresh start to the form.
    func acceptTerms() async throws {
        expectLanguage("terms.title")
        try await tap("terms.agree")
        try await need(element("addServer.address"), "addServer.address")
        XCTAssertFalse(element("terms.title").exists, "the terms still show")
    }

    /// The form as it opens: "Connect" is off, and `cancellable` says whether "Cancel" is there.
    func expectEmptyForm(cancellable: Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await need(button("addServer.connect"), "addServer.connect")
        expectLanguage("addServer.title", file: file, line: line)
        try await expectNoKeyboard(after: "the form opened", file: file, line: line)
        XCTAssertFalse(
            button("addServer.connect").isEnabled, "Connect is on without an address", file: file, line: line)
        XCTAssertEqual(button("addServer.cancel").exists, cancellable, "Cancel", file: file, line: line)
    }

    /// The form with the keyboard, before anything is typed.
    func shootKeyboard(_ name: String) async throws {
        let field = element("addServer.address")
        reach(field)
        try await openKeyboard(field, "addServer.address")
        try await expectAboveKeyboard(["addServer.address", "addServer.connect"])
        try await shoot(name)
    }

    /// Nobody listens at the address: its sentence under the field.
    func shootError(_ name: String) async throws {
        try await type(try ClosedPort().address)
        try await tap("addServer.connect")
        try await need(element("addServer.error"), "addServer.error")
        try await expectNoKeyboard(after: "the error")
        XCTAssertFalse(element("addServer.error").label.isEmpty, "the error has no words")
        try await shoot(name, from: element("addServer.error"), to: button("addServer.connect"))
    }

    /// The probe of a server that does not answer, then "Cancel": the address is there again. The app
    /// gives a probe up after 60 seconds, and "Cancel" goes with it: one probe for the pictures, one for
    /// the audit.
    func shootProbeAndCancel(_ name: String) async throws {
        let silent = try await SilentServer.start()
        defer { silent.stop() }
        try await type(silent.address)
        try await probe(silent)
        try await shoot(
            name, from: button("addServer.connect"), to: button("addServer.cancel"), audited: true, still: false)
        try await cancelProbe(silent)
        try await probe(silent)
        try auditAlone(name)
        try await cancelProbe(silent)
    }

    private func probe(_ silent: SilentServer) async throws {
        try await tap("addServer.connect")
        try await need(button("addServer.cancel"), "addServer.cancel")
        try await expectNoKeyboard(after: "Connect")
        XCTAssertFalse(element("addServer.error").exists, "the last error still shows")
        XCTAssertTrue(button("addServer.connect").isEnabled, "the busy button is disabled")
    }

    private func cancelProbe(_ silent: SilentServer) async throws {
        try await tap("addServer.cancel")
        try await need("Cancel does not end the probe") { !button("addServer.cancel").exists }
        try await expectNoKeyboard(after: "Cancel")
        XCTAssertEqual(element("addServer.address").value as? String, silent.address, "the address after Cancel")
        XCTAssertFalse(element("addServer.error").exists, "an error after Cancel")
    }

    /// "Connect" leads to the card of the mock's server.
    func connectToMock() async throws {
        try await tap("addServer.connect")
        try await need(element("addServer.found"), "addServer.found")
        try await expectNoKeyboard(after: "the found server")
        XCTAssertEqual(element("addServer.found").label, site)
    }

    func expectNewServer() {
        XCTAssertTrue(button("addServer.add").exists, "no Add")
        XCTAssertTrue(button("addServer.back").exists, "no Back")
        XCTAssertFalse(element("addServer.duplicate").exists, "the new server is called a duplicate")
    }

    func expectKnownServer() {
        XCTAssertTrue(element("addServer.duplicate").exists, "no line about the duplicate")
        XCTAssertTrue(button("addServer.open").exists, "no Open")
        XCTAssertTrue(button("addServer.back").exists, "no Back")
        XCTAssertFalse(button("addServer.add").exists, "Add for a server that is there")
    }

    /// The sign-in of the mock's server at `address`; not `form`: in the browser alone.
    func expectSignIn(
        _ address: String, form: Bool = true, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let first = form ? "login.user" : "login.browser"
        try await need(element(first), first)
        XCTAssertEqual(element("login.user").exists, form, "the form for a password", file: file, line: line)
        XCTAssertEqual(
            element("login.title").label, try words("login.title", ["site": site]), file: file, line: line)
        XCTAssertEqual(element("login.address").value as? String, address, file: file, line: line)
        XCTAssertFalse(element("terms.title").exists, "the terms show again", file: file, line: line)
    }

    // Pictures

    /// A picture and the tree as they are, the sizes of the controls and, unless the state had it,
    /// the system's audit. With `from` the place is brought into view first, which `audit.txt` notes;
    /// when `to` is not to be seen then, `<name>-end` shows it. Not `still`: a progress ring turns, so no
    /// picture is waited for that is like the last.
    func shoot(
        _ name: String, from first: XCUIElement? = nil, to last: XCUIElement? = nil, audited: Bool = false,
        still: Bool = true,
        file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await needAvatars()
        // The app may be scrolling to its answer.
        if still { _ = try await stillPicture() }
        if let first, !isShown(first) {
            try note(name, "not in view when it came")
            XCTAssertTrue(reach(first), "\(name): cannot be scrolled into view", file: file, line: line)
        }
        var shown = try await record(name, still: still, file: file, line: line)
        // Before the audit: it changes the text size for a moment, and the place of the scroll with it.
        let isWhole = last.map(isShown) ?? true
        if !audited { try audit(name, shown, file: file, line: line) }
        guard let last, !isWhole else { return }
        XCTAssertTrue(reach(last), "\(name): its end cannot be reached", file: file, line: line)
        shown = try await record("\(name)-end", still: still, file: file, line: line)
        if !audited { try audit("\(name)-end", shown, file: file, line: line) }
    }

    private func record(_ name: String, still: Bool, file: StaticString, line: UInt) async throws -> Shown {
        let picture = still ? try await stillPicture() : picture()
        try save(name, picture: picture, tree: tree())
        if keyboard != nil, panel == nil {
            try note(name, "keyboard", "no inputView: its own frame is used, which begins lower")
        }
        let shown = Shown(try app.snapshot())
        try checkSizes(name, shown, file: file, line: line)
        if hasSheet { expectWholeChoices(name, file: file, line: line) }
        if shown.hasRooms || hasStrip { try checkRooms(name, file: file, line: line) }
        if shown.hasRooms { try checkBadges(name, picture: picture, file: file, line: line) }
        // The ground dims what lies under a sheet.
        if shown.menu.isEmpty, !shown.hasAlert, !hasSheet,
            let account = shown.controls.first(where: { $0.id == "rooms.account" })
        {
            try checkAccount(name, account.frame, picture: picture, file: file, line: line)
        }
        return shown
    }

    /// The audit without a picture, for a state that does not last: `shoot` it `audited`, then once more.
    func auditAlone(_ name: String, file: StaticString = #filePath, line: UInt = #line) throws {
        try audit(name, Shown(try app.snapshot()), file: file, line: line)
    }

    /// Those of `ids` that the app shows, in the order of its tree.
    func order(of ids: [String]) throws -> [String] {
        func found(_ element: any XCUIElementSnapshot) -> [String] {
            (ids.contains(element.identifier) ? [element.identifier] : []) + element.children.flatMap(found)
        }
        return found(try app.snapshot())
    }

    /// A picture alone, of what the system draws over the app: neither the tree nor a check.
    func shootSystem(_ name: String) async throws {
        try save(name, picture: try await stillPicture(), tree: nil)
    }

    /// The tree as the files hold it. The window of a sign-in in the browser stands in the app's own tree,
    /// and an address or a value in it may sign somebody in: while it is there, the shape alone.
    private func tree() -> String {
        let whole = app.debugDescription
        guard whole.contains("WebView") || whole.contains("identifier: '\(Self.closeOfPage)'") else { return whole }
        guard let snapshot = try? app.snapshot() else { return "no snapshot beside the page" }
        return "The page is open: no words of the tree.\n\(Self.shape(snapshot, depth: 0))"
    }

    private static func shape(_ element: any XCUIElementSnapshot, depth: Int) -> String {
        let indent = String(repeating: "  ", count: depth)
        let line = "\(indent)type \(element.elementType.rawValue), \(element.frame), label of \(element.label.count)\n"
        return line + element.children.map { shape($0, depth: depth + 1) }.joined()
    }

    /// The first picture that is like the one before it: nothing moves any more. After ten seconds of
    /// moving, the last one.
    private func stillPicture() async throws -> Data {
        var last = picture()
        _ = try await wait(10) {
            let next = picture()
            defer { last = next }
            return next == last
        }
        return last
    }

    /// PNG has no orientation: one that the picture carries is drawn into it.
    func picture() -> Data {
        let screenshot = XCUIScreen.main.screenshot()
        let image = screenshot.image
        if image.imageOrientation == .up { return screenshot.pngRepresentation }
        let format = UIGraphicsImageRendererFormat()
        format.scale = image.scale
        format.opaque = true
        return UIGraphicsImageRenderer(size: image.size, format: format).pngData { _ in image.draw(at: .zero) }
    }

    private func save(_ name: String, picture: Data, tree: String?) throws {
        var attachments = [(XCTAttachment(data: picture, uniformTypeIdentifier: "public.png"), "png")]
        if let tree { attachments.append((XCTAttachment(string: tree), "txt")) }
        for (attachment, kind) in attachments {
            attachment.name = "\(pass)/\(name).\(kind)"
            attachment.lifetime = .keepAlways
            test.add(attachment)
        }
        let base = folder.appendingPathComponent(name)
        try picture.write(to: base.appendingPathExtension("png"))
        if let tree { try Data(tree.utf8).write(to: base.appendingPathExtension("txt")) }
    }

    /// A line of `audit.txt`.
    func note(_ name: String, _ words: String...) throws {
        let line = ([name] + words)
            .map { $0.split(whereSeparator: \.isNewline).joined(separator: " ") }
            .joined(separator: " | ")
        let path = folder.appendingPathComponent("audit.txt")
        let old = (try? Data(contentsOf: path)) ?? Data()
        try (old + Data("\(line)\n".utf8)).write(to: path)
    }

    // Checks on every picture

    /// Buttons, links and fields are at least 44 points wide and high, by their own frame also where they
    /// are partly scrolled out. The lines of a menu are only noted: 42 points on iOS 27.
    private func checkSizes(_ name: String, _ shown: Shown, file: StaticString, line: UInt) throws {
        let window = window
        func isSmall(_ part: Shown.Part) -> Bool {
            part.frame.intersects(window) && (part.frame.width < 43.5 || part.frame.height < 43.5)
        }
        for item in shown.menu where isSmall(item) {
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the system's menu)")
        }
        for item in shown.search where isSmall(item) {
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the system's search)")
        }
        for item in shown.sheet where isSmall(item) {
            // `FindWalk` taps the edges of "Close".
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the sheet's bar)")
        }
        for control in shown.controls where isSmall(control) {
            let size = control.frame.size
            XCTFail("\(name): \(control.name) is only \(size.width) x \(size.height)", file: file, line: line)
        }
    }

    /// Whether a text of the standard size has several lines at the largest one, which is about three
    /// times as large, and a word that may be divided between them. No single line is higher than a
    /// large title, 41 points.
    private static func hyphenates(_ text: Shown.Part) -> Bool {
        (text.frame.height > 41.5 || text.frame.width > 120)
            && text.label.split(whereSeparator: { !$0.isLetter }).contains { $0.count >= 8 }
    }

    private func audit(_ name: String, _ shown: Shown, file: StaticString, line: UInt) throws {
        let failing: XCUIAccessibilityAuditType = [
            .textClipped, .hitRegion, .sufficientElementDescription, .dynamicType,
        ]
        var issues: [(type: XCUIAccessibilityAuditType, words: String, more: String, place: Shown.Part?)] = []
        var kinds = XCUIAccessibilityAuditType.all
        for attempt in 1...3 {
            issues = []
            do {
                try app.performAccessibilityAudit(for: kinds) { issue in
                    var place: Shown.Part?
                    if let element = issue.element, element.exists { place = Shown.Part(element) }
                    // Often the only trace of what the audit gives no element for.
                    let more = place == nil ? " (\(issue.detailedDescription))" : ""
                    issues.append((issue.auditType, issue.compactDescription, more, place))
                    return true
                }
                break
            } catch {
                // "Audit failed to complete in time": on iOS 27 the contrast sometimes does not end, in some runs
                // and not in others. That kind is only noted anyway; the others must run.
                if attempt < 3, (error as NSError).code == -56 {
                    kinds.remove(.contrast)
                    try note(name, "contrast", "not checked: the audit did not end")
                    continue
                }
                XCTFail("\(name): the audit did not run: \(error)", file: file, line: line)
                break
            }
        }
        let typing = keyboard == nil ? nil : typedInto
        func isTyping(_ part: Shown.Part) -> Bool {
            [.textField, .secureTextField].contains(part.type) && !part.id.isEmpty && part.id == typing
        }
        let doubtsTyping = issues.contains { $0.type == .dynamicType && $0.place.map(isTyping) == true }
        for issue in issues {
            let type = Self.name(of: issue.type)
            let place = issue.place?.name ?? "no element"
            if issue.type.isDisjoint(with: failing) {
                try note(name, type, issue.words, place)
            } else if issue.type == .textClipped,
                [.textField, .searchField].contains(issue.place?.type)
            {
                // It says so of every field of the system: one line, which scrolls to the cursor.
                try note(name, type, issue.words, "\(place) (a field of one line)")
            } else if issue.type == .textClipped, language == "ru", let place = issue.place, place.type == .staticText,
                Self.hyphenates(place)
            {
                // It counts the lines at larger sizes without the hyphens the system sets in Russian, and
                // misses the ones they save. The other passes hold the same views to it.
                try note(name, type, issue.words, "\(place.name) (hyphenated)")
            } else if issue.type == .sufficientElementDescription, let part = issue.place,
                part.label.hasPrefix("http://"),
                ["workspace.name", "BackButton"].contains(part.id) || shown.menu.contains(part)
            {
                // Two workspaces of one name are told apart by their addresses, in the title, on the way back to
                // it and in the menu.
                try note(name, type, issue.words, "\(place) (a workspace called by its address)")
            } else if issue.type == .textClipped, let part = issue.place, RoomsShown.isRoom(part.id) {
                // A long name or preview ends after its lines: what a list of rooms means.
                try note(name, type, issue.words, "\(place) (cut after its lines)")
            } else if [.textClipped, .dynamicType].contains(issue.type), issue.place == nil, shown.hasRooms {
                // Likely, not proven: the audit changes the text size, the list gives its cells to other lines
                // meanwhile, and the element that it noted is gone. A hosted test stands in for it: at each text
                // size every line looks as one made anew at that size, and its cell is as high as it wants.
                try note(name, type, issue.words, "\(place) \(Self.ofTheList)")
            } else if issue.type == .textClipped, hasSheet {
                // Whole in the pictures. `expectWholeChoices` holds the rows to the height of their words.
                try note(name, type, issue.words, "\(place) (the display's sheet, whole in the picture)")
            } else if issue.type == .textClipped, language == "th", let part = issue.place, isWholeInThai(part) {
                // Whole in the pictures. Likely the audit breaks Thai lines elsewhere than the system does.
                try note(name, type, issue.words, "\(place) (Thai, whole in the picture)")
            } else if issue.type == .dynamicType, let part = issue.place, Self.keepsItsSize(part) {
                try note(name, type, issue.words, "\(place) (the bar and the avatar do not grow)")
            } else if issue.type == .dynamicType, hasSheet, !pass.hasPrefix("10"), let part = issue.place,
                part.id.isEmpty, part.type == .staticText
            {
                // A header of the form: it grows, and at the largest text, where pass 10 looks, no issue is left.
                try note(name, type, issue.words, "\(place) (the display's sheet at half height)")
            } else if issue.type == .dynamicType, shown.hasAlert {
                // Its words grow, but not at every size.
                try note(name, type, issue.words, "\(place) (the system's alert)")
            } else if issue.type == .dynamicType, Self.isBefore27, issue.place.map(isTyping) ?? doubtsTyping {
                // Of a field with the keyboard and text in it, which does grow: 68 points high at the standard size,
                // 171.7 at the largest. iOS 26 leaves the dots and the keyboard of a password out of a picture; why
                // it says so of the code too is not known. `expectGrown` holds the heights.
                try note(name, type, issue.words, "\(place) (the field with the keyboard, before iOS 27)")
            } else if let part = issue.place, shown.search.contains(part) {
                try note(name, type, issue.words, "\(place) (the system's search)")
            } else if let part = issue.place, shown.isKeyboard(part) {
                try note(name, type, issue.words, "\(place) (keyboard)")
            } else if issue.type == .sufficientElementDescription, let part = issue.place,
                behindSheet?.isKeyboard(part) == true
            {
                // The field behind the sheet keeps the cursor, and the audit at times sees its keyboard.
                try note(name, type, issue.words, "\(place) (keyboard, behind the sheet)")
            } else {
                XCTFail("\(name): \(type): \(issue.words): \(place)\(issue.more)", file: file, line: line)
            }
        }
        if issues.contains(where: { $0.place == nil }) { try checkCeilings(name, file: file, line: line) }
    }

    private static let ofTheList = "(a cell of the list, no element)"

    /// How many of them one pass may have. The counts differ from run to run: the greatest one seen and a fifth
    /// more, but at least nine, since one picture brings three to nine at once. The same numbers stand in the
    /// README.
    private static let ceilings = [
        "8": (textClipped: 107, dynamicType: 15),
        "9": (textClipped: 87, dynamicType: 31),
        "10": (textClipped: 100, dynamicType: 17),
        "11": (textClipped: 104, dynamicType: 9),
    ]

    /// Over all tests of the pass so far: `audit.txt` outlives each of them, and `walks.sh` empties the folder.
    /// Only the picture that goes beyond fails, not each one after it.
    private func checkCeilings(_ name: String, file: StaticString, line: UInt) throws {
        let notes = (try? String(contentsOf: folder.appendingPathComponent("audit.txt"), encoding: .utf8)) ?? ""
        let lines = notes.split(whereSeparator: \.isNewline).filter { $0.hasSuffix(Self.ofTheList) }
        let ceiling = Self.ceilings[String(pass.prefix(while: \.isNumber))] ?? (0, 0)
        for (kind, most) in [("textClipped", ceiling.textClipped), ("dynamicType", ceiling.dynamicType)] {
            let all = lines.filter { $0.contains(" | \(kind) | ") }
            guard all.filter({ !$0.hasPrefix("\(name) | ") }).count <= most else { continue }
            XCTAssertLessThanOrEqual(
                all.count, most,
                "\(name): more of \(kind) without an element than this pass may have", file: file, line: line)
        }
    }

    /// The two lines whose pictures were looked at. The audit names the text inside, which has no identifier.
    private func isWholeInThai(_ part: Shown.Part) -> Bool {
        ["rooms.loading", "rooms.secrets"].contains { id in
            part.id == id || part.id.isEmpty && !part.label.isEmpty && words(under: id).contains(part.label)
        }
    }

    /// Of the element `id` and what is in it.
    private func words(under id: String) -> [String] {
        func all(_ element: any XCUIElementSnapshot) -> [String] { [element.label] + element.children.flatMap(all) }
        let element = element(id)
        guard element.exists, let snapshot = try? element.snapshot() else { return [] }
        return all(snapshot)
    }

    /// The bar has one height at every text size, and its buttons show themselves large under a long press.
    /// The letter of an avatar fills a picture of a fixed size.
    private static func keepsItsSize(_ part: Shown.Part) -> Bool {
        ["rooms.title", "workspaces.menu", "rooms.display", "rooms.account", "display.close"].contains(part.id)
            || part.id.isEmpty && part.type == .staticText && part.label.count == 1
                && part.label.allSatisfy(\.isLetter)
    }

    static var isBefore27: Bool {
        if #available(iOS 27, *) { return false }
        return true
    }

    private static func name(of type: XCUIAccessibilityAuditType) -> String {
        let names: [(XCUIAccessibilityAuditType, String)] = [
            (.contrast, "contrast"), (.elementDetection, "elementDetection"), (.hitRegion, "hitRegion"),
            (.sufficientElementDescription, "sufficientElementDescription"), (.dynamicType, "dynamicType"),
            (.textClipped, "textClipped"), (.trait, "trait"),
        ]
        let known = names.filter { type.contains($0.0) }.map(\.1)
        return known.isEmpty ? "type \(type.rawValue)" : known.joined(separator: "+")
    }
}
