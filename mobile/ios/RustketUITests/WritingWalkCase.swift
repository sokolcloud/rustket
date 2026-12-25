import XCTest

/// What the walks of the field and the keyboard have in common.
@MainActor
class WritingWalkCase: XCTestCase {
    let app = XCUIApplication()
    var frames: FrameLog!
    var folder: URL!

    override func setUp() async throws {
        continueAfterFailure = true
        guard let shots = ProcessInfo.processInfo.environment["RUSTKET_SHOTS"] else {
            throw XCTSkip("RUSTKET_SHOTS is not set")
        }
        folder = URL(fileURLWithPath: shots, isDirectory: true)
        let method = name.split(whereSeparator: { " []-".contains($0) }).last.map(String.init) ?? "walk"
        frames = FrameLog(folder: folder.appendingPathComponent("frames", isDirectory: true), name: method)
    }

    override func tearDown() { Walk.end() }

    var field: XCUIElement { app.textViews["composer.field"] }
    var send: XCUIElement { app.buttons["composer.send"] }
    var text: String { field.value as? String ?? "" }

    func open(_ host: String = "uikit", size: String? = nil, more: [String: String] = [:]) async throws {
        app.terminate()
        app.launchEnvironment = [
            "RUSTKET_UI_NO_CORE": "1", "RUSTKET_UI_WRITING": host, "RUSTKET_UI_FRAMES": frames.next(),
        ].merging(more) { $1 }
        app.launchArguments = ["-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        if let size { app.launchArguments += ["-UIPreferredContentSizeCategoryName", size] }
        app.launch()
        XCTAssertTrue(field.waitForExistence(timeout: 20), "no page")
        try await rest()
    }

    func until(_ what: String, _ holds: () throws -> Bool) async throws {
        let end = Date().addingTimeInterval(15)
        while try !holds() {
            guard Date() < end else { throw Walk.Stuck(what: what) }
            try await Task.sleep(for: .milliseconds(50))
        }
    }

    var now: FrameLog.Frame {
        get throws {
            guard let frame = frames.last, frame.writing != nil else { throw Walk.Stuck(what: "no page in a frame") }
            return frame
        }
    }

    func writing() throws -> FrameLog.Frame.Writing { try XCTUnwrap(now.writing) }

    /// Until nothing on screen has changed for half a second.
    @discardableResult
    func rest() async throws -> FrameLog.Frame {
        var (last, since) = (try? now, Date())
        try await until("the page does not come to rest") {
            let frame = try? now
            if frame == nil || frame?.lines != last?.lines || frame?.writing?.composer != last?.writing?.composer
                || frame?.lines != nil && frame?.movement != "none" || frame?.writing?.isUnderWay != false
            {
                (last, since) = (frame, Date())
            }
            return Date().timeIntervalSince(since) > 0.5
        }
        return try now
    }

    func isUp(_ frame: FrameLog.Frame) -> Bool {
        frame.writing.map { $0.composer[1] < app.frame.height - 100 } ?? false
    }

    func openKeyboard() async throws {
        field.tap()
        try await until("no keyboard") { try isUp(now) }
        try await rest()
    }

    /// The row of a message with exactly these words in it.
    func sent(_ words: String) -> XCUIElement {
        app.collectionViews["timeline"].descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", words)).firstMatch
    }

    func shoot(_ name: String) {
        let folder = folder.appendingPathComponent("shots", isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let picture = XCUIScreen.main.screenshot().pngRepresentation
        try? picture.write(to: folder.appendingPathComponent("\(name).png"))
    }

    func say(_ line: String) { print("walk: \(line)") }
}
