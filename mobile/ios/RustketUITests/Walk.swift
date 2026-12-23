import UIKit
import XCTest

/// One walk through the app: starts it, does what a person does, and leaves pictures and trees in
/// `<RUSTKET_SHOTS>/<RUSTKET_PASS>`. `walks.sh` gives the variables.
@MainActor
final class Walk {
    /// The walk cannot go on; what it saw last lies beside the pictures as `stuck`.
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

    private let test: XCTestCase
    private let language: String
    private let folder: URL

    private static let locales = ["en": "en_US", "ru": "ru_RU", "th": "th_TH"]
    private static let scripts: [String: ClosedRange<Unicode.Scalar>] = [
        "en": "A"..."z", "ru": "\u{400}"..."\u{4FF}", "th": "\u{E00}"..."\u{E7F}",
    ]
    private static let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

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
        folder = URL(fileURLWithPath: try value("RUSTKET_SHOTS"), isDirectory: true)
            .appendingPathComponent(pass, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    // Starting

    /// A name of `state` that no run had before is a fresh install, the same name a restart.
    static func freshState() -> String { "walk-\(UUID().uuidString)" }

    /// `adding`: "Add a workspace" is open over the workspace that is there.
    func launch(state: String, adding: Bool = false) {
        app.launchArguments = ["-AppleLanguages", "(\(language))", "-AppleLocale", Self.locales[language] ?? ""]
        app.launchEnvironment = ["RUSTKET_UI_STATE": state, "RUSTKET_UI_STILL": "1"]
        if adding { app.launchEnvironment["RUSTKET_UI_ADD"] = "1" }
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
        try? save("stuck", picture: picture(), tree: app.debugDescription)
        throw Stuck(what: what)
    }

    func need(_ element: XCUIElement, _ id: String) async throws {
        try await need("no \(id)") { element.exists }
    }

    // The keyboard and what it leaves free

    var window: CGRect { app.windows.firstMatch.frame }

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

    /// The window without the clock and the keyboard.
    private var free: CGRect {
        let window = window
        let clock = Self.springboard.statusBars.firstMatch
        let top = clock.exists && clock.frame.width == window.width ? clock.frame.maxY : window.minY
        let bottom = keyboard?.minY ?? window.maxY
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

    /// The field and "Connect" lie wholly between the clock and the keyboard.
    func expectFormAboveKeyboard(file: StaticString = #filePath, line: UInt = #line) async throws {
        let field = element("addServer.address")
        let connect = button("addServer.connect")
        let holds = try await wait(40) {
            guard keyboard != nil, field.exists, connect.exists else { return false }
            let free = free
            return field.frame.minY >= free.minY && field.frame.maxY <= free.maxY
                && connect.frame.minY >= free.minY && connect.frame.maxY <= free.maxY
        }
        if holds { return }
        XCTFail(
            "the form is not wholly above the keyboard: field \(Self.text(field)), connect \(Self.text(connect)), "
                + "keyboard \(keyboard.map { "\($0)" } ?? "closed"), window \(window)",
            file: file, line: line)
    }

    private static func text(_ element: XCUIElement) -> String { element.exists ? "\(element.frame)" : "missing" }

    // Scrolling

    /// Wholly to be seen; of what is higher than the screen, its beginning. A button also takes a tap.
    private func isShown(_ element: XCUIElement) -> Bool {
        guard element.exists else { return false }
        let free = free
        let frame = element.frame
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
    private func drag(by distance: CGFloat, in free: CGRect) {
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let x = free.width / 2
        let start = free.height / 2 - distance / 2
        origin.withOffset(CGVector(dx: x, dy: start)).press(
            forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: x, dy: start + distance)),
            withVelocity: .default, thenHoldForDuration: 0.2)
    }

    /// Scrolls to the button and taps it.
    func tap(_ id: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let button = button(id)
        try await need(button, id)
        XCTAssertTrue(reach(button), "\(id) cannot be reached by scrolling", file: file, line: line)
        button.tap()
    }

    // The form

    /// Puts the address in the place of what the field holds; leaves the keyboard open.
    func type(_ address: String) async throws {
        let field = element("addServer.address")
        try await need(field, "addServer.address")
        reach(field)
        if keyboard == nil { field.tap() }
        try await need("the keyboard does not open") { keyboard != nil }
        for attempt in 1...3 {
            try await clear(field)
            field.typeText(address)
            if try await wait(5, { field.value as? String == address }) { return }
            try note("typing", "attempt \(attempt): the field does not hold what was typed")
        }
        try await need("the field does not hold what was typed", timeout: 0) { false }
    }

    /// The tap, on the address below the field's name, puts the cursor behind the last letter that is
    /// seen, which in a long address is not the last.
    private func clear(_ field: XCUIElement) async throws {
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

    // What both walks do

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
        field.tap()
        try await need("the keyboard does not open") { keyboard != nil }
        try await expectFormAboveKeyboard()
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
        try audit(name, Shown(try app.snapshot()), file: #filePath, line: #line)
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
        XCTAssertEqual(element("addServer.found").label, Mock.demoName)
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

    /// The interim screen of the mock's server at `address`.
    func expectWorkspace(_ address: String) async throws {
        try await need(element("workspace.name"), "workspace.name")
        XCTAssertEqual(element("workspace.name").label, Mock.demoName)
        XCTAssertEqual(element("workspace.address").value as? String, address)
        XCTAssertFalse(element("terms.title").exists, "the terms show again")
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
        try save(name, picture: still ? try await stillPicture() : picture(), tree: app.debugDescription)
        if keyboard != nil, panel == nil {
            try note(name, "keyboard", "no inputView: its own frame is used, which begins lower")
        }
        let shown = Shown(try app.snapshot())
        checkSizes(name, shown, file: file, line: line)
        return shown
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
    private func picture() -> Data {
        let screenshot = XCUIScreen.main.screenshot()
        let image = screenshot.image
        if image.imageOrientation == .up { return screenshot.pngRepresentation }
        let format = UIGraphicsImageRendererFormat()
        format.scale = image.scale
        format.opaque = true
        return UIGraphicsImageRenderer(size: image.size, format: format).pngData { _ in image.draw(at: .zero) }
    }

    private func save(_ name: String, picture: Data, tree: String) throws {
        let attachments = [
            XCTAttachment(data: picture, uniformTypeIdentifier: "public.png"), XCTAttachment(string: tree),
        ]
        for (attachment, kind) in zip(attachments, ["png", "txt"]) {
            attachment.name = "\(pass)/\(name).\(kind)"
            attachment.lifetime = .keepAlways
            test.add(attachment)
        }
        let base = folder.appendingPathComponent(name)
        try picture.write(to: base.appendingPathExtension("png"))
        try Data(tree.utf8).write(to: base.appendingPathExtension("txt"))
    }

    /// A line of `audit.txt`.
    private func note(_ name: String, _ words: String...) throws {
        let line = ([name] + words)
            .map { $0.split(whereSeparator: \.isNewline).joined(separator: " ") }
            .joined(separator: " | ")
        let path = folder.appendingPathComponent("audit.txt")
        let old = (try? Data(contentsOf: path)) ?? Data()
        try (old + Data("\(line)\n".utf8)).write(to: path)
    }

    // Checks on every picture

    /// Buttons, links and fields are at least 44 points wide and high, by their own frame also where they
    /// are partly scrolled out.
    private func checkSizes(_ name: String, _ shown: Shown, file: StaticString, line: UInt) {
        let window = window
        for control in shown.controls where control.frame.intersects(window) {
            let size = control.frame.size
            if size.width < 43.5 || size.height < 43.5 {
                XCTFail("\(name): \(control.name) is only \(size.width) x \(size.height)", file: file, line: line)
            }
        }
    }

    /// No text of one line is as high at the standard size: a large title has 41 points.
    private static let oneLine: CGFloat = 41.5

    private func audit(_ name: String, _ shown: Shown, file: StaticString, line: UInt) throws {
        let failing: XCUIAccessibilityAuditType = [
            .textClipped, .hitRegion, .sufficientElementDescription, .dynamicType,
        ]
        var issues: [(type: XCUIAccessibilityAuditType, words: String, place: Shown.Part?)] = []
        do {
            try app.performAccessibilityAudit(for: .all) { issue in
                var place: Shown.Part?
                if let element = issue.element, element.exists { place = Shown.Part(element) }
                issues.append((issue.auditType, issue.compactDescription, place))
                return true
            }
        } catch {
            XCTFail("\(name): the audit did not run: \(error)", file: file, line: line)
        }
        for issue in issues {
            let type = Self.name(of: issue.type)
            let place = issue.place?.name ?? "no element"
            if issue.type.isDisjoint(with: failing) {
                try note(name, type, issue.words, place)
            } else if issue.type == .textClipped, issue.place?.type == .textField {
                // It says so of every field of the system: one line, which scrolls to the cursor.
                try note(name, type, issue.words, "\(place) (a field of one line)")
            } else if issue.type == .textClipped, language == "ru", let place = issue.place, place.type == .staticText,
                place.frame.height > Self.oneLine
            {
                // It counts the lines at larger sizes without the hyphens the system sets in Russian, and
                // misses the ones they save. The other passes hold the same views to it.
                try note(name, type, issue.words, "\(place.name) (hyphenated)")
            } else if let part = issue.place, shown.isKeyboard(part) {
                try note(name, type, issue.words, "\(place) (keyboard)")
            } else {
                XCTFail("\(name): \(type): \(issue.words): \(place)", file: file, line: line)
            }
        }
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
