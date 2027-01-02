import XCTest

/// The steps of the walks that open files. The file's own page, the player of films and the sheet for sharing are the
/// system's. A failure names a file by the end of its message's id.
extension Walk {
    static func atFiles(_ test: XCTestCase) async throws -> (Walk, Mock.Server) {
        try await inTalk(test, .files, scene: "files")
    }

    /// The line of a file in its row; `id`: of the message.
    func fileLine(_ id: String, _ number: Int = 0) -> XCUIElement { button("row.\(id).file.\(number)") }

    /// What the line says of a file that does not simply stand there; nil: nothing.
    func fileSays(_ id: String, _ number: Int = 0) -> String? {
        let state = element("row.\(id).file.\(number).state")
        return state.exists ? state.label : nil
    }

    var filePage: XCUIElement { element("file.page") }

    func bringFile(_ id: String, _ number: Int = 0) async throws {
        try await reachPlace(fileLine(id, number), "the file in \(id)")
    }

    func tapFile(_ id: String, _ number: Int = 0) async throws {
        try await touch(fileLine(id, number), "the file in \(id)")
    }

    func needFilePage(_ what: String) async throws { try await need("no page of \(what)") { filePage.exists } }

    func needNoFilePage(_ what: String) async throws {
        try await need("the page of a file stays, \(what)") { !filePage.exists }
    }

    /// Nothing lies over the room, and nothing comes within `seconds`.
    func expectNoFile(
        _ what: String, for seconds: TimeInterval = 2, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        if try await wait(seconds, { filePage.exists || shareSheet.exists }) {
            XCTFail("a file opens after \(what)", file: file, line: line)
        }
    }

    /// By the button of the system's page for documents, looked for anew each time.
    func closeDocument() async throws {
        for round in 1...3 {
            let close = try await documentClose()
            if close.exists { close.tap() }
            if try await wait(10, { !filePage.exists }) {
                try await needPageRest()
                return
            }
            if round < 3 { try note("a document", "lost tap", "its page stays") }
        }
        try await needNoFilePage("after its button")
    }

    /// The bar also has the document's name, a button that opens a menu, and on a slow machine it is there first.
    private func documentClose() async throws -> XCUIElement {
        let known = app.buttons["QLOverlayDoneButtonAccessibilityIdentifier"].firstMatch
        let others = filePage.navigationBars.buttons.matching(NSPredicate(format: "NOT label ENDSWITH 'Actions Menu'"))
        let isKnown = try await wait(20) { known.exists || !filePage.exists }
        let close = isKnown ? known : others.firstMatch
        guard filePage.exists else { return close }
        if !isKnown { try note("a document", "no known button", "the first one of its bar is taken") }
        try await need("no button that closes a document") { close.exists || !filePage.exists }
        if close.exists { try await restingFrame(of: close, "the button that closes a document") }
        return close
    }

    /// The player's buttons go by themselves: a tap brings them back.
    func closeFilm() async throws {
        let close = app.buttons["Close Button"].firstMatch
        for _ in 1...6 {
            if close.exists, close.isHittable {
                close.tap()
                if try await wait(5, { !filePage.exists }) {
                    try await needPageRest()
                    return
                }
            } else {
                tapWindow(at: CGPoint(x: window.midX, y: window.height * 0.7))
                _ = try await wait(2) { close.exists && close.isHittable }
            }
        }
        try await needNoFilePage("after its button")
    }

    func closeShare() async throws {
        try await dismissShare()
        try await needPageRest()
    }

    /// It is on its way, and the line says how much of it is there.
    func needDownloading(_ id: String, _ number: Int = 0) async throws {
        try await need("the file in \(id) does not say that it loads") { (try? isDownloading(id, number)) == true }
    }

    func isDownloading(_ id: String, _ number: Int = 0) throws -> Bool {
        let starts = [try beginning("mobile.files.downloading"), try beginning("room_render.downloading")]
        return fileSays(id, number).map { said in starts.contains { said.hasPrefix($0) } } == true
    }

    func needFailedFile(_ id: String, _ number: Int = 0) async throws {
        let (start, retry) = (
            try beginning("room_render.download_failed"), try words("room_timeline.retry")
        )
        try await need("the file in \(id) does not say why it is not there") {
            fileSays(id, number).map { $0.hasPrefix(start) && $0.contains(retry) } == true
        }
    }

    func needQuietFile(_ id: String, _ number: Int = 0) async throws {
        try await need("the file in \(id) still says something") {
            fileLine(id, number).exists && fileSays(id, number) == nil
        }
    }

    /// How often the server was asked for it.
    func asked(_ server: Mock.Server, _ word: String) async throws -> Int {
        try await mock.downloads(server)["\(Place.files.id(word))-file"] ?? 0
    }

    // Sounds

    /// The player of a sound, as VoiceOver has it.
    func player(_ id: String) -> XCUIElement { element("row.\(id).file.0.player") }

    func needSound(_ id: String, _ key: String, _ what: String) async throws {
        let state = try words(key)
        try await need("the sound in \(id) is not \(key), \(what)") {
            player(id).exists && (player(id).value as? String)?.hasPrefix(state) == true
        }
    }

    func needNoSound(_ id: String, _ what: String) async throws {
        try await need("the sound in \(id) is still open, \(what)") {
            player(id).exists && (player(id).value as? String ?? "").isEmpty
        }
    }

    /// As the row writes it.
    var soundTime: String? { element("player.time").exists ? element("player.time").label : nil }
}

/// A sound that a walk makes itself.
enum Tone {
    /// A WAV of so many seconds: long enough that it does not end by itself while a slow machine looks.
    static func wave(seconds: Int) -> Data {
        let (rate, count) = (8000, 8000 * seconds)
        func bytes(_ value: Int, _ size: Int) -> Data { Data((0..<size).map { UInt8(value >> (8 * $0) & 0xFF) }) }
        var file = Data("RIFF".utf8) + bytes(36 + count, 4) + Data("WAVEfmt ".utf8)
        for (value, size) in [(16, 4), (1, 2), (1, 2), (rate, 4), (rate, 4), (1, 2), (8, 2)] {
            file += bytes(value, size)
        }
        let turn = (0..<20).map { UInt8(128 + ($0 < 10 ? 20 : -20)) }
        file += Data("data".utf8) + bytes(count, 4)
        for _ in 0..<(count / turn.count) { file += turn }
        return file
    }
}
