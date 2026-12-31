import XCTest

/// Pass 41: what opening and sending files shows, dark, in Russian and at the largest text, upright and turned.
final class FilesGalleryWalk: WalkCase {
    private static let (files, inbox) = (Walk.Place.files, Walk.Place.inbox)

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    @MainActor
    private func both(_ walk: Walk, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await steps("")
        try await walk.turn()
        try await steps("-turned")
        try await walk.turn(to: .portrait)
    }

    /// Each kind of file in its row, one that is not there, one on its way.
    @MainActor
    func testRows() async throws {
        let (walk, server) = try await Walk.atFiles(self)
        let (missing, slow) = (Self.files.id("missing"), Self.files.id("slow"))
        try await walk.bringFile(missing)
        try await walk.tapFile(missing)
        try await walk.needFailedFile(missing)
        try await both(walk) { turned in
            try await walk.bringFile(missing)
            try await walk.needPageRest()
            try await walk.shoot("rows-01-missing\(turned)")
        }
        try await walk.mock.answer(server, on: .file, how: .hold)
        try await walk.bringFile(slow)
        try await walk.tapFile(slow)
        try await walk.needDownloading(slow)
        try await both(walk) { turned in
            try await walk.bringFile(slow)
            try await walk.shoot("rows-02-loading\(turned)", audited: true, still: false)
        }
        for (number, word) in ["long-name", "video", "zip", "pdf"].enumerated() {
            try await both(walk) { turned in
                try await walk.bringFile(Self.files.id(word))
                try await walk.needPageRest()
                try await walk.shoot("rows-0\(number + 3)-\(word)\(turned)", audited: true)
            }
        }
    }

    /// The bar of a sound that waits, and the page of a file that cannot be shown.
    @MainActor
    func testSoundAndPage() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading("files")
        let sound = try await walk.mock.upload(
            server, Tone.wave(seconds: 300), as: "rain.wav", type: "audio/wav", to: Self.files.rid)
        try await walk.enter(Self.files)
        try await walk.bringFile(sound)
        try await walk.tapFile(sound)
        try await walk.needSound(sound, "mobile.audio.playing", "after a tap")
        try await walk.tapFile(sound)
        try await walk.needSound(sound, "mobile.audio.paused", "after a second tap")
        try await both(walk) { turned in
            try await walk.bringFile(sound)
            try await walk.needPageRest()
            try await walk.shoot("sound-01-paused\(turned)")
        }
        let empty = Self.files.id("empty")
        try await walk.bringFile(empty)
        try await walk.tapFile(empty)
        try await walk.need(walk.element("file.said"), "file.said")
        try await both(walk) { turned in
            try await walk.need(walk.element("file.said"), "file.said\(turned)")
            try await walk.shoot("page-01-empty\(turned)")
        }
        try await walk.touch(walk.button("file.close"), "file.close")
        try await walk.needNoFilePage("after \"Close\"")
    }

    /// The sheet with one file that can go and one that is too large; the strip with one on its way and one that waits;
    /// then with one that has failed.
    @MainActor
    func testSending() async throws {
        let names = ["tools.txt", "hall.bin", "tools-of-the-workshop-by-the-window.txt"]
        try PhoneFiles.put(
            [
                names[0]: Data("one hammer\n".utf8), names[1]: Data(count: 6 << 20), names[2]: Data("a saw\n".utf8),
            ], for: self)
        let (walk, server) = try await Walk.inTalk(self, Self.inbox, scene: "files")
        try await walk.openChooser(.files)
        try await walk.chooseFiles(names)
        try await walk.need("no sheet with three files") { walk.button("send.cancel").exists && walk.chosen(1).exists }
        let tooLarge = try walk.beginning("room_composer.upload.too_large")
        try await walk.need("the large one does not say why it cannot go") {
            (1...3).contains { walk.chosen($0).exists && walk.chosen($0).label.contains(tooLarge) }
        }
        try await both(walk) { turned in try await walk.shoot("sheet-01\(turned)") }
        try await walk.shootEnd("sheet-02-end")
        let large = try XCTUnwrap(
            (1...3).first { walk.chosen($0).exists && walk.chosen($0).label.contains(tooLarge) })
        try await walk.reachInSheet(walk.button("send.file.\(large).remove"), up: false)
        try await walk.tapRested("send.file.\(large).remove")
        try await walk.need("the large one stays") { !walk.chosen(3).exists }
        try await walk.reachInSheet(walk.button("send.go"), up: true)
        try await walk.mock.answer(server, on: .media, how: .hold)
        try await walk.tapSend()
        try await walk.needNoSendSheet("after \"Send\"")
        try await walk.need("no strip") { walk.upload(1).exists }
        try await both(walk) { turned in
            try await walk.shoot("strip-01-moving\(turned)", audited: true, still: false)
        }
        try await walk.mock.answer(server, on: .confirm, how: .error)
        try await walk.mock.answer(server, on: .media, how: .ok)
        try await walk.needFailedUpload(1)
        try await both(walk) { turned in
            try await walk.needPageRest()
            try await walk.shoot("strip-02-failed\(turned)", audited: true)
        }
        try await walk.mock.answer(server, on: .confirm, how: .ok)
        try await walk.tapRested("upload.1.discard")
    }
}

extension Walk {
    /// A finger draws the sheet's list until the button is whole on the screen.
    func reachInSheet(_ button: XCUIElement, up: Bool) async throws {
        for _ in 1...12 {
            if button.exists, button.isHittable, window.contains(button.frame) { return }
            let list = sendSheet.scrollViews.firstMatch
            if up { list.swipeUp(velocity: 400) } else { list.swipeDown(velocity: 400) }
        }
        throw stuck("a button of the sheet cannot be reached")
    }

    /// The sheet's words and its button, which lie under the files at a large text.
    func shootEnd(_ name: String) async throws {
        try await reachInSheet(button("send.go"), up: true)
        try await shoot(name)
    }
}
