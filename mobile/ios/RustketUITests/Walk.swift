import QuartzCore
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

    /// What ends a test in which no finger came down within `soon` seconds after the change that it was meant for. Where
    /// each was late the machine is too slow, and the test has proved nothing: it is skipped, not failed, for
    /// `EditButtonTests`, `RoomEditTests` and `RoomComposerTests` hold the same rule by a clock of their own.
    static func noFinger(_ what: String, soon: Double, late: [Double?]) -> any Error {
        let times = late.map { $0.map { "\(Int($0 * 1000)) ms" } ?? "unknown" }.joined(separator: ", ")
        let words = "\(late.count) times no \(what) within \(soon) s: \(times)"
        guard late.allSatisfy({ $0.map { $0 > soon } == true }) else { return Stuck(what: words) }
        return XCTSkip("this machine is too slow: \(words)")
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
    /// The app takes the screen for one that is recorded.
    var isCaptured = false
    /// The site name of the server that the walk adds.
    var site = Mock.demoName
    /// The field whose text was typed last: the keyboard's while that is open.
    var typedInto: String?
    /// The last look before the message on screen was found: it goes 10 seconds after it came, and on a slow machine a
    /// look takes seconds. Nil: the first look has found it, and nobody knows how long it had been there.
    var sawMessage: Date?
    /// Before the deed that has brought it, where the walk has told: it is no older.
    var messageAsked: Date?
    /// Before the tap that opened the last room.
    var entered = Date()
    /// "Room list display" lies over the rooms.
    var hasSheet = false
    /// The screen with the keyboard that the open sheet has put away.
    var behindSheet: Shown?
    /// The app draws its animations.
    var isAnimated = false
    /// What an open room's list shows in every frame; nil: the app is not asked to tell it.
    var frames: FrameLog?
    /// Every picture of rooms waits for these.
    var avatars: ServerAvatars?
    /// The app has notifications, answered by the Mac; nil: it has none at all.
    var pushes: Pushes?
    /// Where the app writes the place of every finger that comes down in it, and how the finger goes.
    private let touches: URL

    private let test: XCTestCase
    let language: String
    /// Another text size than that of the pass, by the system's name for it.
    var textSize: String?
    private let strings: Strings
    let folder: URL

    private static let locales = ["en": "en_US", "ru": "ru_RU", "th": "th_TH"]
    private static let scripts: [String: ClosedRange<Unicode.Scalar>] = [
        "en": "A"..."z", "ru": "\u{400}"..."\u{4FF}", "th": "\u{E00}"..."\u{E7F}",
    ]
    static let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    /// `other`: another language than that of the pass.
    init(_ test: XCTestCase, language other: String? = nil) throws {
        self.test = test
        let environment = ProcessInfo.processInfo.environment
        func value(_ name: String) throws -> String {
            guard let value = environment[name], !value.isEmpty else { throw Missing(what: "\(name) is not set") }
            return value
        }
        mock = Mock(control: try value("RUSTKET_MOCK"))
        pass = try value("RUSTKET_PASS")
        language = try other ?? value("RUSTKET_LANGUAGE")
        guard Self.locales[language] != nil else { throw Missing(what: "RUSTKET_LANGUAGE is not en, ru or th") }
        strings = try Self.strings(language)
        folder = URL(fileURLWithPath: try value("RUSTKET_SHOTS"), isDirectory: true)
            .appendingPathComponent(pass, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        touches = FileManager.default.temporaryDirectory.appendingPathComponent("touches-\(UUID().uuidString)")
    }

    /// `audit.txt` of the pass; nil without the variables of `walks.sh`.
    nonisolated static var notes: URL? {
        let environment = ProcessInfo.processInfo.environment
        guard let shots = environment["RUSTKET_SHOTS"], let pass = environment["RUSTKET_PASS"] else { return nil }
        return URL(fileURLWithPath: shots, isDirectory: true).appendingPathComponent(pass, isDirectory: true)
            .appendingPathComponent("audit.txt")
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
    var method: String {
        test.name.split(whereSeparator: { " []-".contains($0) }).last.map(String.init) ?? "walk"
    }

    // Starting

    /// A name of `state` that no run had before is a fresh install, the same name a restart.
    static func freshState() -> String { "walk-\(UUID().uuidString)" }

    /// `adding`: "Add a workspace" is open over the workspace that is there.
    func launch(state: String, adding: Bool = false) {
        // A run that was cut off may have left it on, and no finger comes to the app as it is then.
        #if compiler(>=6.4)
            if #available(iOS 27, *), XCUIDevice.shared.voiceOverService.isEnabled {
                try? XCUIDevice.shared.voiceOverService.disable()
                try? note("voice", "VoiceOver was on from before")
            }
        #endif
        app.launchArguments = ["-AppleLanguages", "(\(language))", "-AppleLocale", Self.locales[language] ?? ""]
        if let textSize { app.launchArguments += ["-UIPreferredContentSizeCategoryName", textSize] }
        app.launchEnvironment = ["RUSTKET_UI_STATE": state]
        if !isAnimated { app.launchEnvironment["RUSTKET_UI_STILL"] = "1" }
        if let frames { app.launchEnvironment["RUSTKET_UI_FRAMES"] = frames.next() }
        if adding { app.launchEnvironment["RUSTKET_UI_ADD"] = "1" }
        if let now { app.launchEnvironment["RUSTKET_UI_NOW"] = now }
        if inMemory { app.launchEnvironment["RUSTKET_UI_MEMORY"] = "1" }
        if isCaptured { app.launchEnvironment["RUSTKET_UI_CAPTURED"] = "1" }
        app.launchEnvironment["RUSTKET_UI_BACKGROUND"] = "1"
        app.launchEnvironment["RUSTKET_UI_TOUCHES"] = touches.path
        if let pushes { app.launchEnvironment.merge(pushes.environment) { $1 } }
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
        let came = fingers
        let end = touchLines.last.map { Self.isEnd($0) ? ", \($0)" : ", still down" } ?? ""
        try? note(
            "stuck-\(method)", what,
            "fingers so far: \(came.count), the last at \(came.last ?? "no place")\(end)")
        throw stuck(what)
    }

    /// The end of the walk, with a picture of what it saw last.
    func stuck(_ what: String) -> Stuck {
        try? save("stuck-\(method)", picture: picture(), tree: tree())
        return Stuck(what: what)
    }

    /// The seconds after which the app gives up a file of which nothing more comes. The mock sends half of a held one,
    /// and only of a large one (from 128 KiB on) a little more now and then.
    static let heldFile: TimeInterval = 30

    /// What the walk has seen of a request that the server holds, once more: the app gives it up after `limit` seconds,
    /// which a picture or an audit takes on a slow machine. False: it may have done so, which is noted. `sent`: before
    /// the tap that has asked for it.
    func isUnderWay(
        _ what: String, since sent: Date, limit: TimeInterval = 60, _ holds: () throws -> Bool
    ) async throws -> Bool {
        if try holds() { return true }
        // Of a look that took long nobody knows when it was answered.
        guard Date().timeIntervalSince(sent) > limit * 5 / 6 else { throw stuck("\(what): not under way any more") }
        try note(what, "too slow", "the app gives this up after \(Int(limit)) seconds")
        return false
    }

    func need(_ element: XCUIElement, _ id: String) async throws {
        try await need("no \(id)") { element.exists }
    }

    /// Where the element stands, once two looks a moment apart find it at the same place.
    @discardableResult
    func restingFrame(of element: XCUIElement, _ id: String) async throws -> CGRect {
        let end = Date().addingTimeInterval(40)
        var frame = element.frame
        while true {
            try await Task.sleep(nanoseconds: 200_000_000)
            let last = frame
            frame = element.frame
            if frame == last { return frame }
            if Date() > end { try await need("\(id) does not come to rest", timeout: 0) { false } }
        }
    }

    /// The places of the fingers that came down in the app so far, as "x y".
    var fingers: [String] { touchLines.filter { !Self.isEnd($0) } }

    /// The app's record: "x y" of a finger that came down, and of one that went "x y after n ms" behind "up",
    /// "cancelled" or "lost".
    private var touchLines: [String] {
        ((try? String(contentsOf: touches, encoding: .utf8)) ?? "").split(separator: "\n").map(String.init)
    }

    /// When the last finger came down in the app, by the clock of the frames and at the latest: its end was written
    /// `after` so many ms. Nil: it is still there, or none came.
    func lastFinger() async throws -> Double? {
        guard try await wait(5, { touchLines.last.map(Self.isEnd) ?? false }), let end = touchLines.last,
            let held = end.split(separator: " ").dropLast().last.flatMap({ Double($0) }),
            let written = try FileManager.default.attributesOfItem(atPath: touches.path)[.modificationDate] as? Date
        else { return nil }
        return CACurrentMediaTime() + written.timeIntervalSinceNow - held / 1000
    }

    /// The last finger was not lifted, but taken from the app.
    var wasTakenAway: Bool { touchLines.last.map { $0.hasPrefix("cancelled ") || $0.hasPrefix("lost ") } ?? false }

    /// No finger is on the screen.
    var hasLifted: Bool { touchLines.last.map(Self.isEnd) ?? true }

    private static func isEnd(_ line: String) -> Bool {
        ["up ", "cancelled ", "lost "].contains(where: line.hasPrefix)
    }

    /// One tap that comes to the app. The simulator loses one now and then, before the app hears of it, or takes the
    /// finger away before it is lifted: only then there is another, with a line in `audit.txt`. One that was lifted and
    /// did nothing is the app's fault.
    func touch(_ element: XCUIElement, _ id: String) async throws {
        // Counted once for all rounds: a finger of an earlier round that comes late counts, too.
        let before = fingers.count
        for _ in 1...3 {
            element.tap()
            if try await wait(10, { fingers.count > before }) { return try await touchAgain(element, id) }
            // The app's main thread may stand still, with the finger in its queue: a query waits for it. The answer does
            // not matter, since the tap may have taken the element away.
            _ = element.exists
            if try await wait(2, { fingers.count > before }) { return try await touchAgain(element, id) }
            try note(id, "lost tap", "no finger came down in the app")
        }
        try await need("no tap on \(id) comes to the app", timeout: 0) { false }
    }

    /// Once, and only when the app's record says that the last finger was taken away, over an element that is still
    /// there under it.
    private func touchAgain(_ element: XCUIElement, _ id: String) async throws {
        _ = try await wait(2) { touchLines.last.map(Self.isEnd) ?? false }
        guard let end = touchLines.last, end.hasPrefix("cancelled "), let place = fingers.last else { return }
        let numbers = place.split(separator: " ").compactMap { Double($0) }
        guard numbers.count == 2, element.exists, element.isHittable, element.isEnabled,
            element.frame.contains(CGPoint(x: numbers[0], y: numbers[1]))
        else { return }
        try note(id, "lost tap", "the finger was taken away: \(end)")
        element.tap()
    }

    // The keyboard and what it leaves free

    var window: CGRect { app.windows.firstMatch.frame }

    /// Turns the phone and waits until the window has turned: on the way it is larger than the screen and lies
    /// askew, and a tap goes elsewhere.
    func turn(to orientation: UIDeviceOrientation = .landscapeLeft) async throws {
        let from = XCUIDevice.shared.orientation
        XCUIDevice.shared.orientation = orientation
        if try await wait(15, { isTurned(to: orientation) }) { return }
        // On a slow machine iOS 26.5 at times says that the phone was turned and leaves the window as it is, for good.
        // Turned back and once more it goes; an app that does not turn stays as it is and fails here.
        try note("turned-twice-\(method)", "\(orientation.rawValue) after \(from.rawValue)", "\(window)")
        XCUIDevice.shared.orientation = orientation.isLandscape ? .portrait : .landscapeLeft
        try await Task.sleep(nanoseconds: 2_000_000_000)
        XCUIDevice.shared.orientation = orientation
        try await needTurned(to: orientation)
    }

    func needTurned(to orientation: UIDeviceOrientation) async throws {
        try await need("the window does not turn") { isTurned(to: orientation) }
    }

    private func isTurned(to orientation: UIDeviceOrientation) -> Bool {
        let (short, long) = (Self.screen.width, Self.screen.height)
        let size = orientation.isLandscape ? CGSize(width: long, height: short) : Self.screen
        return window == CGRect(origin: .zero, size: size)
    }

    /// Upright, in points.
    private static let screen: CGSize = {
        let screen = XCUIScreen.main.screenshot().image
        let (one, other) = (screen.size.width, screen.size.height)
        return CGSize(width: min(one, other), height: max(one, other))
    }()

    /// The visible panel, which begins above the frame the keyboard itself gives; nil while it is closed.
    var keyboard: CGRect? {
        // A snapshot, or nil: it may go between two questions.
        guard let keyboard = Self.place(app.keyboards.firstMatch) else { return nil }
        let frame = panel ?? keyboard
        return frame.isEmpty || frame.minY >= window.maxY ? nil : frame
    }

    private var panel: CGRect? {
        Self.place(app.otherElements["inputView"].firstMatch).flatMap { $0.isEmpty ? nil : $0 }
    }

    static func place(_ element: XCUIElement) -> CGRect? {
        element.exists ? (try? element.snapshot())?.frame : nil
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
        if !hasSheet, let search = Self.place(search) { bottom = min(bottom, search.minY - 10) }
        if let message = Self.place(element("message.text")) { bottom = min(bottom, message.minY) }
        // In a room, less the bar: what lies over its list at both ends.
        if let room = frames?.last?.free { (top, bottom) = (max(top, room.lowerBound), min(bottom, room.upperBound)) }
        return CGRect(x: window.minX, y: top, width: window.width, height: bottom - top)
    }

    /// Where the ground of a message begins, 12 points above its words; without one there is no end.
    private var messageTop: CGFloat {
        let message = element("message.text")
        guard message.exists, let words = try? message.snapshot() else { return .infinity }
        return words.frame.minY - 12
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
        // The audit scrolls a list too, at times so far up that the cell of its last line is gone.
        for _ in 0..<5 where !last.exists { drag(by: -free.height * 0.7, in: free) }
        XCTAssertTrue(reach(last), "\(name): its end cannot be reached", file: file, line: line)
        shown = try await record("\(name)-end", still: still, file: file, line: line)
        if !audited { try audit("\(name)-end", shown, file: file, line: line) }
    }

    private func record(_ name: String, still: Bool, file: StaticString, line: UInt) async throws -> Shown {
        // A message goes by itself, and may have gone when the numbers are looked for in this picture.
        let message = messageTop
        let picture = still ? try await stillPicture() : picture()
        try save(name, picture: picture, tree: tree())
        if keyboard != nil, panel == nil {
            try note(name, "keyboard", "no inputView: its own frame is used, which begins lower")
        }
        let shown = Shown(try app.snapshot())
        try checkSizes(name, shown, file: file, line: line)
        if hasSheet { expectWholeChoices(name, file: file, line: line) }
        let isElsewhere = ["room.title", "thread.bar", "threads.list"].contains { element($0).exists }
        if shown.hasRooms || hasStrip && !isElsewhere { try checkRooms(name, file: file, line: line) }
        if shown.hasThreads { try checkThreads(name, file: file, line: line) }
        if shown.hasTimeline { try await checkTimeline(name, file: file, line: line) }
        if shown.hasRooms {
            try checkBadges(name, picture: picture, above: min(message, messageTop), file: file, line: line)
        }
        // The ground dims what lies under a sheet.
        if shown.menu.isEmpty, !shown.hasAlert, !hasSheet,
            let account = shown.controls.first(where: { $0.id == "rooms.account" })
        {
            try checkAccount(name, account.frame, picture: picture, file: file, line: line)
        }
        return shown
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
}
