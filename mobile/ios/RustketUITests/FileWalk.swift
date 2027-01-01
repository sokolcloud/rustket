import XCTest

/// Pass 39: the files of messages are opened, loaded, heard and shared. Each test starts by itself on a server of its
/// own; the mock counts how often each file was asked for.
final class FileWalk: WalkCase {
    private static let room = Walk.Place.files

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    // Every way

    /// Documents on the system's page, asked for once; closed, the room stands where it stood.
    @MainActor
    func testDocuments() async throws {
        let (walk, server) = try await Walk.atFiles(self)
        for word in ["long-name", "csv", "text", "pdf"] {
            let id = Self.room.id(word)
            try await walk.bringFile(id)
            let before = try walk.frame
            for round in 1...(word == "pdf" ? 2 : 1) {
                try await walk.tapFile(id)
                try await walk.needFilePage(word)
                try await walk.shootSystem("document-\(word)\(round == 1 ? "" : "-again")")
                try await walk.closeDocument()
                try walk.expectSamePlace(before, "\(word) was closed")
                try await walk.needQuietFile(id)
            }
            let asked = try await walk.asked(server, word)
            XCTAssertEqual(asked, 1, "how often \(word) was asked for")
        }
        try await walk.expectNoKeyboard(after: "documents")
        try await walk.shoot("document-end")
    }

    /// What the system's page does not show goes to the sheet for sharing; one without a byte says so, and a message that
    /// comes meanwhile is read only once the page has gone. One that is not there says it in its row.
    @MainActor
    func testOthers() async throws {
        let (walk, server) = try await Walk.atFiles(self)
        let missing = Self.room.id("missing")
        try await walk.bringFile(missing)
        try await walk.tapFile(missing)
        try await walk.needFailedFile(missing)
        try await walk.expectNoFile("one that is not there")
        try await walk.shoot("others-01-missing")
        try await walk.pullToEnd()

        let empty = Self.room.id("empty")
        try await walk.bringFile(empty)
        try await walk.tapFile(empty)
        try await walk.need(walk.element("file.said"), "file.said")
        XCTAssertEqual(walk.element("file.said").label, try walk.words("mobile.viewer.not_a_picture"))
        let reads = try await walk.mock.reads(server).count
        try await walk.mock.message(server, in: Self.room.rid, from: "leo", "It was empty from the start")
        try await walk.expectNoRead(server, after: reads, "under the page of a file")
        try await walk.shoot("others-02-empty")
        try await walk.touch(walk.button("file.close"), "file.close")
        try await walk.needNoFilePage("after \"Close\"")
        try await walk.pullToEnd()
        try await walk.needRead(server, Self.room.rid, after: reads)

        try await walk.bringFile(empty)
        try await walk.tapFile(empty)
        try await walk.tapRested("file.share")
        try await walk.needSheet("\"Share\" of one that cannot be shown")
        try await walk.needNoFilePage("under the sheet")
        try await walk.closeShare()

        for word in ["slow", "unknown", "zip", "html"] {
            let id = Self.room.id(word)
            try await walk.bringFile(id)
            let before = try walk.frame
            try await walk.tapFile(id)
            try await walk.needSheet(word)
            if word == "zip" { try await walk.shootSystem("others-03-sheet") }
            try await walk.closeShare()
            try walk.expectSamePlace(before, "the sheet of \(word) has gone")
            try await walk.expectNoFile("the sheet of \(word)", for: 1)
        }
    }

    // Loading

    /// Stopped and asked for again, failed and tried again, two at once, and one file for the room and its thread.
    @MainActor
    func testLoading() async throws {
        let (walk, server) = try await Walk.atFiles(self)
        let (slow, csv) = (Self.room.id("slow"), Self.room.id("csv"))
        try await walk.mock.answer(server, on: .file, how: .hold)
        try await walk.bringFile(slow)
        let before = try walk.frame
        try await walk.tapFile(slow)
        try await walk.needDownloading(slow)
        try walk.expectSamePlace(before, "a file loads")
        try await walk.shoot("loading-01-held", audited: true, still: false)
        try await walk.tapFile(slow)
        try await walk.needQuietFile(slow)
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await walk.expectNoFile("a stopped download")
        try await walk.tapFile(slow)
        try await walk.needSheet("after another try")
        try await walk.closeShare()
        var asked = try await walk.asked(server, "slow")
        XCTAssertEqual(asked, 2, "how often a stopped file was asked for")

        try await walk.bringFile(csv)
        for how in [Mock.How.error, .cut] {
            try await walk.mock.answer(server, on: .file, how: how)
            try await walk.tapFile(csv)
            try await walk.needFailedFile(csv)
        }
        try await walk.shoot("loading-02-failed")
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await walk.bringFile(csv)
        try await walk.tapFile(csv)
        try await walk.needFilePage("csv")
        try await walk.closeDocument()

        // Two at once: the one that was tapped last opens, and the other is only loaded.
        let (text, pdf) = (Self.room.id("text"), Self.room.id("pdf"))
        try await walk.bringFile(pdf)
        try await walk.mock.answer(server, on: .file, how: .hold)
        let sent = Date()
        try await walk.tapFile(pdf)
        try await walk.needDownloading(pdf)
        try await walk.tapFile(text)
        try await walk.needDownloading(text)
        XCTAssertNotNil(walk.fileSays(pdf), "the first one stops for the second")
        try await walk.shoot("loading-03-two", audited: true, still: false)
        let isHeld = try await walk.isUnderWay("loading-03-two", since: sent, limit: Walk.heldFile) {
            try walk.isDownloading(pdf) && walk.isDownloading(text)
        }
        // Of two that the app has given up none opens.
        guard isHeld else { return }
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await walk.needFilePage("the last of two")
        try await walk.closeDocument()
        try await walk.expectNoFile("the last of two was closed")
        try await walk.tapFile(pdf)
        try await walk.needFilePage("the first of two")
        try await walk.closeDocument()
        for word in ["pdf", "text"] {
            asked = try await walk.asked(server, word)
            XCTAssertEqual(asked, 1, "how often \(word) was asked for")
        }
    }

    // Sound and film

    /// Played, paused, moved; another sound or a film ends it, and so does the way out of the room. In the background it
    /// waits at its place.
    @MainActor
    func testSound() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("files")
        let long = try await walk.mock.upload(
            server, Tone.wave(seconds: 300), as: "rain.wav", type: "audio/wav", to: Self.room.rid)
        let other = try await walk.mock.upload(
            server, Tone.wave(seconds: 200), as: "wind.wav", type: "audio/wav", to: Self.room.rid)
        try await walk.enter(Self.room)
        try await walk.bringFile(long)
        try await walk.tapFile(long)
        try await walk.needSound(long, "mobile.audio.playing", "after a tap")
        let first = walk.soundTime
        try await walk.need("the time stands while it plays") { walk.soundTime != nil && walk.soundTime != first }
        try await walk.expectNoFile("a sound", for: 0)
        try await walk.tapFile(long)
        try await walk.needSound(long, "mobile.audio.paused", "after a second tap")
        let paused = walk.soundTime
        if try await walk.wait(2, { walk.soundTime != paused }) { XCTFail("the time goes on after the pause") }
        try await walk.shoot("sound-01-paused")

        let bar = walk.app.sliders.matching(NSPredicate(format: "enabled == true")).firstMatch
        bar.adjust(toNormalizedSliderPosition: 0.5)
        try await walk.need("a finger on the bar moves nothing") { walk.soundTime != paused }
        let moved = try XCTUnwrap(walk.soundTime)
        XCTAssertTrue(moved.hasPrefix("2:") || moved.hasPrefix("1:"), "the bar's middle is at \(moved)")
        try await walk.needSound(long, "mobile.audio.paused", "after a finger on the bar")

        try await walk.tapFile(long)
        try await walk.needSound(long, "mobile.audio.playing", "at another place")
        XCUIDevice.shared.press(.home)
        try await walk.need("the app does not go to the background") { walk.app.state != .runningForeground }
        walk.app.activate()
        try await walk.needSound(long, "mobile.audio.paused", "after the home screen")
        XCTAssertFalse(walk.soundTime?.hasPrefix("0:0") ?? true, "it begins anew after the home screen")
        try await walk.needPageRest()

        try await walk.bringFile(other)
        try await walk.tapFile(other)
        try await walk.needSound(other, "mobile.audio.playing", "the second one")
        try await walk.needNoSound(long, "a second one plays")
        let film = Self.room.id("video")
        try await walk.bringFile(film)
        try await walk.tapFile(film)
        try await walk.needFilePage("the film")
        try await walk.shootSystem("sound-02-film")
        try await walk.closeFilm()
        try await walk.bringFile(other)
        try await walk.needNoSound(other, "a film was shown")
        try await walk.tapFile(other)
        try await walk.needSound(other, "mobile.audio.playing", "once more")
        try await walk.goBack()
        try await walk.enter(Self.room)
        try await walk.bringFile(other)
        try await walk.needNoSound(other, "the room was left")
    }

    // The menu and threads

    /// "Share file" of a message with one, and each by its name of one with two. In a thread a file opens as in the room:
    /// that of a reply, and that of the first message, which the room has loaded already.
    @MainActor
    func testMenuAndThread() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("files")
        let (two, pdf) = ("two-files", Self.room.id("pdf"))
        try await walk.mock.post(server, Walk.twoFiles(two))
        try await walk.mock.reply(server, to: pdf, in: Self.room.rid, from: "leo", "Is this the new one?")
        try await walk.enter(Self.room)
        try await walk.bringFile(two, 1)
        try await walk.openMenu("m:\(two)", at: walk.fileLine(two, 1).frame.center)
        let names = try ["friday.txt", "boxes.csv"].map { try walk.words("mobile.files.share_named", ["name": $0]) }
        for name in names { XCTAssertTrue(walk.app.buttons[name].exists, "\(name) is not in the menu") }
        XCTAssertFalse(try walk.entry(.share).exists, "\"Share file\" beside two names")
        try await walk.shoot("menu-01-two", audited: true)
        try await walk.touch(walk.app.buttons[names[1]].firstMatch, "the second file in the menu")
        try await walk.needSheet("the second of two files")
        try await walk.closeShare()
        var asked = try await [walk.asked(server, "csv"), walk.asked(server, "text")]
        XCTAssertEqual(asked, [1, 0], "another file was loaded")

        try await walk.bringFile(pdf)
        try await walk.openMenu(Self.room.line("pdf"), at: walk.fileLine(pdf).frame.center)
        XCTAssertTrue(try walk.choices().contains(.share), "no \"Share file\"")
        try await walk.choose(.share)
        try await walk.needSheet("\"Share file\"")
        try await walk.closeShare()

        try await walk.touch(try await walk.way(pdf, .replies), "row.thread")
        try await walk.need("no page of the thread") { walk.element("thread.bar").exists }
        try await walk.needPageRest()
        try await walk.bringFile(pdf)
        try await walk.tapFile(pdf)
        try await walk.needFilePage("the first message of a thread")
        try await walk.closeDocument()
        XCTAssertTrue(walk.element("thread.bar").exists, "the thread goes with the page of its file")
        asked = try await [walk.asked(server, "pdf")]
        XCTAssertEqual(asked, [1], "a file that the room has is loaded for the thread")
        try await walk.leaveThread(to: Self.room)

        let reply = Self.room.id("thread-r1")
        try await walk.touch(try await walk.way(Self.room.id("thread"), .replies), "row.thread")
        try await walk.need("the reply with a file is not there") { walk.fileLine(reply).exists }
        try await walk.needPageRest()
        try await walk.tapFile(reply)
        try await walk.needFilePage("a reply")
        try await walk.closeDocument()
        try await walk.shoot("thread-01-reply")
    }

    // What takes it away

    /// Turned it stays, a deleted message leaves it to the person, a link into another room and the end of the session
    /// take it away.
    @MainActor
    func testTakenAway() async throws {
        let (walk, server) = try await Walk.atFiles(self)
        let (empty, zip, text) = (Self.room.id("empty"), Self.room.id("zip"), Self.room.id("text"))
        try await walk.bringFile(text)
        try await walk.tapFile(text)
        try await walk.needFilePage("text")
        try await walk.turn()
        XCTAssertTrue(walk.filePage.exists, "the page goes when the phone is turned")
        try await walk.shootSystem("away-01-turned")
        try await walk.turn(to: .portrait)
        try await walk.mock.delete(server, text, in: Self.room.rid)
        try await walk.expectStaysOrGoes(text)
        try walk.openLink(to: "path=channel/roadmap", of: server)
        try await walk.needPlace("roadmap")
        try await walk.needNoFilePage("after a link into another room")
        try await walk.expectNoFile("a link into another room")
        try await walk.needPageRest()

        try await walk.toRooms()
        try await walk.enter(Self.room)
        XCTAssertFalse(walk.fileLine(text).exists, "the deleted message is still there")
        try await walk.bringFile(zip)
        try await walk.tapFile(zip)
        try await walk.needSheet("zip")
        try walk.openLink(to: "path=channel/roadmap", of: server)
        try await walk.needPlace("roadmap")
        try await walk.need("the sheet stays after a link") { !walk.shareSheet.exists }
        try await walk.needPageRest()

        try await walk.toRooms()
        try await walk.enter(Self.room)
        try await walk.bringFile(empty)
        try await walk.tapFile(empty)
        try await walk.need(walk.element("file.said"), "file.said")
        try await walk.mock.forceLogout(server)
        try await walk.need(walk.element("login.notice"), "login.notice")
        try await walk.needNoFilePage("after the sign-out")
        try await walk.shoot("away-02-signed-out", audited: true)
    }
}

extension Walk {
    /// The message of an open document was deleted: `audit.txt` says what the page does.
    func expectStaysOrGoes(_ id: String) async throws {
        let goes = try await wait(5) { !filePage.exists }
        try note("a deleted message", "its open document", goes ? "goes" : "stays")
    }

    /// A message with two files of the room.
    static func twoFiles(_ id: String) -> [String: Any] {
        let files = [("friday.txt", "text", "text/plain"), ("boxes.csv", "csv", "text/csv")]
        return [
            "_id": id, "rid": Place.files.rid, "msg": "",
            "attachments": files.map { name, word, type -> [String: Any] in
                [
                    "title": name, "title_link": "/file-upload/\(Place.files.id(word))-file/\(name)",
                    "title_link_download": true, "type": "file", "description": "",
                    "format": name.split(separator: ".").last.map { $0.uppercased() } ?? "",
                    "fileType": type,
                ]
            },
        ]
    }
}
