import UIKit
import XCTest

/// Pass 40: files are chosen on the system's pages, by a finger, and sent. Each test starts by itself on a server of its
/// own, which counts what came. The photos are those that every simulator has; the files lie in "On My iPhone" for as long
/// as their test runs.
final class SendWalk: WalkCase {
    private static let inbox = Walk.Place.inbox
    private static let tools = Data("one hammer, two saws\n".utf8)
    private static let words = "From the garden"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    @MainActor
    private func enter(_ files: [String: Data] = [:]) async throws -> (Walk, Mock.Server) {
        try PhoneFiles.put(files, for: self)
        return try await Walk.inTalk(self, Self.inbox, scene: "files")
    }

    /// How the photos' names begin. The number behind it is another one on iOS 26.5 than on 27.3.
    private static let photos = ["IMG_", "IMG_"]

    /// Two photos with words: the sheet, the strip while the server holds them, and what arrived says no place. The
    /// keyboard is there again after the sheet.
    @MainActor
    func testPhotos() async throws {
        let (walk, server) = try await enter()
        try await walk.openField()
        try await walk.openChooser(.photos)
        try await walk.choosePhotos(2)
        try await walk.needChosen(Self.photos)
        try await walk.writeWithFiles(Self.words)
        try await walk.need("\"Send\" stays off") { walk.button("send.go").isEnabled }
        try await walk.shoot("photos-01-sheet")
        try await walk.mock.answer(server, on: .media, how: .hold)
        try await walk.tapSend()
        try await walk.needNoSendSheet("after \"Send\"")
        try await walk.needStrip(Self.photos, "on their way")
        try await walk.need("the keyboard does not come back") { walk.keyboard != nil }
        try await walk.needPageRest()
        XCTAssertTrue(walk.typed.isEmpty, "the words of the files stand in the room's field")
        try await walk.shoot("photos-02-strip", audited: true, still: false)
        try await walk.mock.answer(server, on: .media, how: .ok)
        let sent = try await walk.needArrived(server, 2, "photos")
        try await walk.need("the strip stays") { !walk.upload(1).exists }
        XCTAssertEqual(sent.map(\.rid), [Self.inbox.rid, Self.inbox.rid])
        XCTAssertEqual(sent.map(\.tmid), [nil, nil], "sent into a thread")
        // They come in any order. The first photo is the larger one.
        let bySize = sent.sorted { $0.size > $1.size }.map { max($0.textLength, $0.captionLength) }
        XCTAssertEqual(bySize, [Self.words.count, 0], "the words go with the first one")
        try await expectNoPlace(walk, server, sent)
        // The newest message is the second photo, whole.
        let newest = try await walk.mock.messages(server, in: Self.inbox.rid).last
        let id = try XCTUnwrap(newest?.id)
        try await walk.need("the newest photo is not in the room") { walk.element("row.\(id)").exists }
        try await walk.needPageRest()
        try await walk.shoot("photos-03-there")
    }

    /// By the bytes that the server has: they are pictures, and those of the phone say a place.
    @MainActor
    private func expectNoPlace(_ walk: Walk, _ server: Mock.Server, _ sent: [Mock.Upload]) async throws {
        let own = try PhoneFiles.photos(sent.count)
        XCTAssertEqual(
            own.map(PhotoFacts.hasPlace), sent.map { _ in true },
            "the newest photos are not those that a simulator comes with: they say no place")
        for (number, upload) in sent.enumerated() {
            let bytes = try await walk.mock.file(server, try XCTUnwrap(upload.file))
            XCTAssertEqual(bytes.count, upload.size, "photo \(number + 1)")
            XCTAssertTrue(PhotoFacts.isPicture(bytes), "photo \(number + 1) is no picture")
            XCTAssertFalse(PhotoFacts.hasPlace(bytes), "photo \(number + 1) says where it was taken")
        }
    }

    /// "Cancel" and a finger down end each of the system's pages, "+" opens it again, and what is chosen then arrives.
    /// Of a file of the page "Files" no copy stays behind.
    @MainActor
    func testThePagesEnd() async throws {
        let (walk, server) = try await enter(["tools.txt": Self.tools])
        for (page, name) in [(Walk.Chooser.photos, "photos"), (.files, "files")] {
            try await walk.openChooser(page)
            try await walk.shootSystem("pages-01-\(name)")
            try await walk.cancelChooser(page)
            try await walk.expectNoKeyboard(after: "\"Cancel\" of \(name)")
            try await walk.openChooser(page)
            try await walk.pullChooserDown(page)
            try await walk.expectNoKeyboard(after: "a finger down over \(name)")
            XCTAssertFalse(walk.button("send.go").exists, "a sheet without a file")
        }
        try await walk.openChooser(.photos)
        try await walk.choosePhotos(1)
        try await walk.needChosen([Self.photos[0]])
        try await walk.touch(walk.button("send.cancel"), "send.cancel")
        try await walk.needNoSendSheet("after \"Cancel\"")

        try await walk.openChooser(.files)
        let watch = try PassingWatch()
        defer { watch.end() }
        try await walk.chooseFiles(["tools.txt"])
        try await walk.needChosen(["tools.txt"])
        let passed = watch.seen.filter { $0.hasSuffix("/tools.txt") && !$0.contains("rustket-ui/") }
        try walk.note("the page Files", "copies in tmp", passed.sorted().joined(separator: ", "))
        XCTAssertTrue(passed.allSatisfy { $0 == "\(PhoneFiles.inbox)/tools.txt" }, "copies lie elsewhere: \(passed)")
        let left = try PhoneFiles.passing().filter { $0.hasPrefix("\(PhoneFiles.inbox)/") }
        XCTAssertEqual(left.count, 0, "copies stay behind")
        try await walk.tapSend()
        let sent = try await walk.needArrived(server, 1, "a file")
        XCTAssertEqual(sent.first?.size, Self.tools.count)
        XCTAssertEqual(sent.first?.nameLength, "tools.txt".count)
    }

    /// One that is too large says so in the sheet at once, one of a type that the server does not take when it was to go;
    /// what can go goes. One that fails on its way stands in the strip, goes again or is thrown away.
    @MainActor
    func testRefused() async throws {
        let names = ["tools.txt", "hall.bin", "setup.exe"]
        let (walk, server) = try await enter([
            names[0]: Self.tools, names[1]: Data(count: 6 << 20), names[2]: Data("MZ".utf8),
        ])
        try await walk.openChooser(.files)
        try await walk.chooseFiles(names)
        try await walk.need("no sheet with three files") { walk.chosen(3).exists }
        let tooLarge = try walk.beginning("room_composer.upload.too_large")
        try await walk.need("nobody says that one is too large") {
            (1...3).contains { walk.chosen($0).label.contains(tooLarge) }
        }
        let large = try XCTUnwrap((1...3).first { walk.chosen($0).label.contains(tooLarge) })
        for name in names {
            let rows = (1...3).filter { ($0 == large) == (name == names[1]) }
            XCTAssertTrue(rows.contains { walk.chosen($0).label.contains(name) }, "\(name) is not there")
        }
        try await walk.shoot("refused-01-sheet")
        // A cross rests after a change.
        try await walk.tapRested("send.file.\(large).remove")
        try await walk.need("the large one stays") { !walk.chosen(3).exists }
        try await walk.tapSend()
        try await walk.needArrived(server, 1, "beside a refused one")
        try await walk.needChosen([names[2]], "after the other one went")
        let refused = try walk.words("mobile.refusal.file_type_not_allowed")
        try await walk.need("nobody says that the program was refused") { walk.chosen(1).label.contains(refused) }
        try await walk.shoot("refused-02-type")
        try await walk.tapRested("send.file.1.remove")
        try await walk.needNoSendSheet("without a file")

        try await walk.mock.answer(server, on: .media, how: .error)
        for round in 1...2 {
            try await walk.openChooser(.files)
            try await walk.chooseFiles([names[0]])
            try await walk.needChosen([names[0]])
            try await walk.tapSend()
            try await walk.needFailedUpload(1)
            if round == 1 {
                try await walk.needPageRest()
                try await walk.shoot("refused-03-strip")
                try await walk.mock.answer(server, on: .media, how: .ok)
                try await walk.tapRested("upload.1.retry")
                try await walk.needArrived(server, 2, "after \"Retry\"")
                try await walk.mock.answer(server, on: .media, how: .error)
            } else {
                try await walk.tapRested("upload.1.discard")
            }
            try await walk.need("the strip stays") { !walk.upload(1).exists }
        }
        try await walk.needArrived(server, 2, "after \"Discard\"")
    }

    // Beside the page

    /// One that fails while another room is open says so there, and "Show" leads to it. Signing out asks first; "Cancel"
    /// leaves the file, which still goes out.
    @MainActor
    func testFailsElsewhere() async throws {
        let (walk, server) = try await enter(["tools.txt": Self.tools])
        try await walk.mock.answer(server, on: .media, how: .hold)
        try await walk.openChooser(.files)
        try await walk.chooseFiles(["tools.txt"])
        try await walk.needChosen(["tools.txt"])
        try await walk.tapSend()
        try await walk.needStrip(["tools.txt"], "held")
        try await walk.goBack()
        try await walk.enter(.files)
        // What is held stays so with another answer: the second step fails.
        try await walk.mock.answer(server, on: .confirm, how: .error)
        let asked = Date()
        try await walk.mock.answer(server, on: .media, how: .ok)
        try await walk.needMessage("no message about the file that failed", since: asked)
        try await walk.shoot("elsewhere-01-message", audited: true)
        if try await !walk.tapMessage("message.show") {
            try await walk.goBack()
            try await walk.enter(Self.inbox)
        }
        try await walk.needPlace(Self.inbox.name)
        try await walk.needFailedUpload(1)
        try await walk.needPageRest()
        try await walk.shoot("elsewhere-02-failed")

        try await walk.toRooms()
        try await walk.openAccount()
        try await walk.tap("home.signOut")
        let what = try walk.words("mobile.leave.files")
        try await walk.needAlert("mobile.leave.unsent_title", ["what": what])
        try walk.expectAlert(says: [try walk.words("mobile.leave.unsent", ["what": what])])
        try await walk.shoot("elsewhere-03-question")
        try await walk.answer("e2e.cancel")
        try await walk.needNoAlert()
        try await walk.goBack()
        try await walk.enter(Self.inbox)
        try await walk.needStrip(["tools.txt"], "after \"Cancel\"")
        try await walk.mock.answer(server, on: .confirm, how: .ok)
        try await walk.tapRested("upload.1.retry")
        try await walk.needArrived(server, 1, "after \"Retry\"")
        try await walk.need("the strip stays") { !walk.upload(1).exists }
    }

    /// The sheet goes under another room and under a thread, and is there again with its files and words.
    @MainActor
    func testSheetWaits() async throws {
        let (walk, server) = try await enter(["tools.txt": Self.tools])
        try await walk.openChooser(.files)
        try await walk.chooseFiles(["tools.txt"])
        try await walk.needChosen(["tools.txt"])
        try await walk.writeWithFiles(Self.words)
        for (number, link) in ["channel/roadmap", "channel/inbox?msg=\(Self.inbox.id("thread-r1"))"].enumerated() {
            try walk.openLink(to: "path=\(link)", of: server)
            if number == 0 {
                try await walk.needPlace("roadmap")
            } else {
                try await walk.need("no page of the thread") { walk.element("thread.bar").exists }
            }
            try await walk.needNoSendSheet("under a link")
            try await walk.needPageRest()
            try await walk.shoot("waits-0\(number + 1)", audited: true)
            if number == 0 {
                // The link has put this room in the place of the other one.
                try await walk.toRooms()
                try await walk.openRoom(Self.inbox.rid, Self.inbox.name)
            } else {
                try await walk.stepBack()
            }
            try await walk.needChosen(["tools.txt"], "back from another page")
            XCTAssertEqual(walk.element("send.words").value as? String, Self.words, "the words with the file")
        }
        try await walk.tapSend()
        let sent = try await walk.needArrived(server, 1, "after two other pages")
        XCTAssertEqual(sent.map { max($0.textLength, $0.captionLength) }, [Self.words.count])
    }

    // Elsewhere

    /// Into a thread; no button where the server takes no file; a picture that is pasted.
    @MainActor
    func testThreadAndPaste() async throws {
        let (walk, server) = try await enter(["tools.txt": Self.tools])
        let thread = Self.inbox.id("thread")
        try await walk.touch(try await walk.way(thread, .replies), "row.thread")
        try await walk.need("no page of the thread") { walk.element("thread.bar").exists }
        try await walk.needPageRest()
        try await walk.openChooser(.files)
        try await walk.chooseFiles(["tools.txt"])
        try await walk.needChosen(["tools.txt"])
        try await walk.tapSend()
        let sent = try await walk.needArrived(server, 1, "in the thread")
        XCTAssertEqual(sent.map(\.tmid), [thread], "not in the thread")
        try await walk.need("the file is not in the thread") { walk.row("tools.txt").exists }
        try await walk.needPageRest()
        try await walk.shoot("thread-01-sent")
        try await walk.leaveThread(to: Self.inbox)

        // The simulator's own pasteboard: nothing of the Mac's is read.
        let picture = Drawn.plain(.orange, 600, 400)
        UIPasteboard.general.setData(picture, forPasteboardType: "public.png")
        try await walk.openField()
        try await walk.pastePicture()
        try await walk.need("no sheet with the pasted picture") { walk.chosen(1).exists }
        XCTAssertTrue(walk.chosen(1).label.contains("image.png"), "it is called by the system's random word")
        try await walk.shoot("paste-01-sheet")
        try await walk.tapSend()
        let all = try await walk.needArrived(server, 2, "the pasted picture")
        XCTAssertNil(all.last?.tmid, "the picture went into the thread")
        let bytes = try await walk.mock.file(server, try XCTUnwrap(all.last?.file))
        XCTAssertTrue(PhotoFacts.isPicture(bytes), "what was pasted is no picture")

        try await walk.toRooms()
        try await walk.enter(.noUploads)
        XCTAssertTrue(walk.field.exists, "nothing can be written there")
        XCTAssertFalse(walk.button("room.attach").exists, "a button where the server takes no file")
        try await walk.shoot("no-uploads-01")
        try await walk.openField()
        walk.field.press(forDuration: 1.2)
        if try await walk.wait(4, { walk.app.menuItems["Paste"].exists }) {
            XCTFail("\"Paste\" for a picture where none is taken")
        }
        UIPasteboard.general.items = []
    }

    /// The app is put away with a file on its way: it arrives, and the room has it once.
    @MainActor
    func testPutAway() async throws {
        let (walk, server) = try await enter(["tools.txt": Self.tools])
        try await walk.mock.answer(server, on: .media, how: .hold)
        try await walk.openChooser(.files)
        try await walk.chooseFiles(["tools.txt"])
        try await walk.needChosen(["tools.txt"])
        try await walk.tapSend()
        try await walk.needStrip(["tools.txt"], "held")
        XCUIDevice.shared.press(.home)
        try await walk.need("the app does not go to the background") { walk.app.state != .runningForeground }
        try await walk.mock.answer(server, on: .media, how: .ok)
        try await walk.needArrived(server, 1, "while the app is away")
        walk.app.activate()
        try await walk.need("the strip stays after the way back") {
            walk.app.state == .runningForeground && !walk.upload(1).exists
        }
        try await walk.need("the file is not in the room") { walk.row("tools.txt").exists }
        try await walk.needPageRest()
        try await walk.needArrived(server, 1, "after the way back")
        try await walk.shoot("away-01-back")
    }
}

extension Walk {
    /// By the bar's button, to whatever lies below.
    func stepBack() async throws {
        let back = app.navigationBars.buttons.firstMatch
        try await need(back, "way back")
        try await touch(back, "way back")
    }

    /// To the rooms, however many pages lie between.
    func toRooms() async throws {
        for _ in 1...4 {
            if element("rooms.title").exists, !element("room.title").exists { return }
            try await stepBack()
            _ = try await wait(3) { element("rooms.title").exists && !element("room.title").exists }
        }
        try await need("no way back to the rooms") { element("rooms.title").exists }
    }

    /// Into the empty field, by the system's menu; the keyboard is open.
    func pastePicture() async throws {
        let paste = app.menuItems["Paste"].firstMatch
        for round in 1...2 {
            field.press(forDuration: 1.2)
            try await need(paste, "\"Paste\"")
            try await restingFrame(of: paste, "\"Paste\"")
            paste.tap()
            if try await wait(15, { sendSheet.exists || button("send.go").exists }) { return }
            if round == 1 { try note("paste", "chosen again", "no sheet came") }
        }
        throw stuck("nothing comes of \"Paste\"")
    }
}
