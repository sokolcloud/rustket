import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// What a tap on a file of a room does, and what lies over the room then.
@MainActor
final class RoomFilesTests: WritingAppTestCase {
    private let gate = Gate()
    private let place = FilePlace(message: "m1", number: 0)

    override func tearDown() async throws {
        gate.open()
        try await super.tearDown()
        XCTAssertEqual(loadedFiles.copies, [], "every copy goes")
    }

    private func file(
        _ id: String = "m1", _ name: String = "plan.html", media: FileMedia = .other, at ms: Int64 = 1000
    ) -> MessageRow {
        Records.message(id, at: ms, attachments: [RowRecords.file(name: name, media: media)])
    }

    /// The core has the file, with this type, once the gate is open.
    private func gives(_ type: String?, held: Bool = false) {
        a.onDownload { [loadedFiles, gate] _ in
            if held { await gate.pass() }
            loadedFiles["/core/secret"] = LoadedBytes.of(type)
            return DownloadedFile(path: "/core/secret", contentType: type, size: 10)
        }
    }

    private func enter(_ rows: MessageRow...) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open()
        model.draw(in: Records.setting())
        try await publish(rows, in: room, model)
        return (model, room)
    }

    private func publish(
        _ rows: [MessageRow], in room: FakeRoom, _ model: RoomModel, version: UInt64 = 50, more: Bool = false
    ) async throws {
        try room.publish(Records.timeline(rows, more: more, version: version))
        try await waitUntil("drawn") {
            model.view.lines.filter(\.isMessage).map(\.id) == rows.map { "m:\($0.id)" }
                && model.newest?.version == version
        }
    }

    private func waitLoaded(_ model: RoomModel) async throws {
        let file = try XCTUnwrap(model.file(at: place))
        try await waitUntil("loaded") { model.files.account.downloads.isThere(file) }
    }

    func testATapLoadsAndOpensByTheTypeOfTheServer() async throws {
        gives("application/pdf")
        let (model, _) = try await enter(file())
        XCTAssertEqual(model.files.tap(place), .download)
        try await waitUntil("opened") { model.files.handed != nil }
        let handed = try XCTUnwrap(model.files.handed)
        guard case .system = handed.how else { return XCTFail("not the system's page") }
        XCTAssertEqual(loadedFiles.names, ["plan.html.pdf"])
        XCTAssertTrue(model.isCovered)
        // What is under it does not count as read.
        XCTAssertFalse(model.around.isInFront())
        XCTAssertTrue(model.isAppInFront())
        model.files.close(handed.number + 1)
        XCTAssertNotNil(model.files.handed)
        model.files.close(handed.number)
        XCTAssertFalse(model.isCovered)
        XCTAssertTrue(model.around.isInFront())
        try await waitUntil("the copy gone") { loadedFiles.copies.isEmpty }
        // It is there: opened at once, and nothing is asked for.
        XCTAssertEqual(model.files.tap(place), .openFile)
        try await waitUntil("opened") { model.files.handed != nil }
        XCTAssertEqual(a.downloads.count, 1)
    }

    func testEachTypeHasItsWay() async throws {
        let (model, _) = try await enter(file())
        let cases: [(String?, String)] = [
            ("text/html", "share"), (nil, "share"), ("video/mp4", "video"), ("audio/mpeg", "player"),
            ("image/png", "viewer"), ("image/svg+xml", "share"), ("image/heic", "share"),
        ]
        for (type, wanted) in cases {
            app.accounts.first { $0.id == "a" }?.downloads.drop()
            gives(type)
            XCTAssertEqual(model.files.tap(place), .download)
            try await waitUntil("opened as \(wanted)") { model.isCovered }
            let way =
                switch model.files.handed?.how {
                case .system?: "system"
                case .share?: "share"
                case .video?: "video"
                case .player?: "player"
                case .unreadable?: "unreadable"
                case nil: model.viewer == nil ? "nothing" : "viewer"
                }
            XCTAssertEqual(way, wanted)
            model.closeOver()
            XCTAssertFalse(model.isCovered)
        }
        XCTAssertEqual(loadedFiles.names, ["plan.html", "plan.html", "plan.html", "plan.html"])
    }

    /// What its first bytes do not bear out goes to the sheet, under its own name.
    func testTheBytesAreLookedAtToo() async throws {
        a.onDownload { [loadedFiles] _ in
            loadedFiles["/core/secret"] = Data("<html>".utf8)
            return DownloadedFile(path: "/core/secret", contentType: "application/rtf", size: 6)
        }
        let (model, _) = try await enter(file("m1", "letter.rtf"))
        model.files.tap(place)
        try await waitUntil("opened") { model.files.handed != nil }
        guard case .share? = model.files.handed?.how else { return XCTFail("not the sheet") }
        XCTAssertEqual(loadedFiles.names, ["letter.rtf"])
    }

    func testAFileThatCannotBeShownSaysSoAndCanBeShared() async throws {
        gives("application/pdf")
        loadedFiles.breaksPDF("/core/secret")
        let (model, _) = try await enter(file("m1", "plan\u{202E}.pdf"))
        model.files.tap(place)
        try await waitUntil("said") { model.files.handed != nil }
        let handed = try XCTUnwrap(model.files.handed)
        XCTAssertEqual(handed.how, .unreadable)
        XCTAssertEqual(handed.words.map(Texts.english.resolve), "This file cannot be shown here.")
        XCTAssertEqual(handed.title, "plan.pdf")
        XCTAssertTrue(model.isCovered)
        XCTAssertEqual(loadedFiles.names, [])
        model.files.share(handed.place)
        XCTAssertNil(model.files.handed, "its page makes room")
        // The page of the first one says that it has gone.
        model.files.close(handed.number)
        try await waitUntil("shared") { model.files.handed != nil }
        guard case .share? = model.files.handed?.how else { return XCTFail("not the sheet") }
        XCTAssertNil(model.files.handed?.words)
    }

    func testAFileThatIsGoneWhenItIsOpenedIsSaid() async throws {
        gives("video/mp4")
        let (model, _) = try await enter(file())
        loadedFiles.losesStarts()
        model.files.tap(place)
        try await waitUntil("said") { app.messages.current != nil }
        XCTAssertNil(model.files.handed)
    }

    /// The disk refuses it, and it is not the sender's to see that.
    func testANameThatTheDiskRefusesIsReplaced() async throws {
        gives("application/pdf")
        loadedFiles.refuses { $0.contains("plan") }
        let (model, _) = try await enter(file())
        model.files.share(place)
        try await waitUntil("shared") { model.files.handed != nil }
        XCTAssertEqual(loadedFiles.names, ["file.html"])
        XCTAssertNil(app.messages.current)
    }

    func testASecondTapCancels() async throws {
        gives("application/pdf", held: true)
        let (model, _) = try await enter(file())
        XCTAssertEqual(model.files.tap(place), .download)
        XCTAssertEqual(model.files.tap(place), .cancel)
        XCTAssertEqual(model.files.state(of: try XCTUnwrap(model.file(at: place))), .idle)
        gate.open()
        try await quietWindow(0.1)
        XCTAssertFalse(model.isCovered)
        XCTAssertNil(app.messages.current)
    }

    /// The player of the row has it, and the lock of an encrypted one makes no difference.
    func testASoundIsThePlayersAndAnUnknownPlaceNothing() async throws {
        let (model, _) = try await enter(file(media: .audio))
        XCTAssertEqual(model.files.tap(place), .audio)
        XCTAssertEqual(model.files.tap(FilePlace(message: "m1", number: 7)), .none)
        XCTAssertEqual(model.files.tap(FilePlace(message: "m1", number: -1)), .none)
        XCTAssertEqual(model.files.tap(FilePlace(message: "m9", number: 0)), .none)
        XCTAssertEqual(a.downloads.count, 0)
    }

    /// It is loaded all the same.
    func testNothingOpensOnceThePersonDoesSomethingElse() async throws {
        gives("application/pdf", held: true)
        let other = Records.message("m2", at: 2000, body: RowRecords.plain("words"))
        let (model, room) = try await enter(file(), other)
        model.files.tap(place)
        model.acts()
        gate.open()
        try await waitLoaded(model)
        try await quietWindow(0.1)
        XCTAssertFalse(model.isCovered)
        XCTAssertEqual(loadedFiles.names, [])
        XCTAssertEqual(room.count("detach"), 0)
    }

    func testNothingOpensUnderTheCardOfAPersonNorAfterIt() async throws {
        gives("application/pdf", held: true)
        let (model, _) = try await enter(file())
        model.files.tap(place)
        app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNotNil(app.people?.over)
        gate.open()
        try await waitLoaded(model)
        try await quietWindow(0.1)
        XCTAssertNil(model.files.handed)
        app.people?.closeOver()
        try await quietWindow(0.05)
        XCTAssertNil(model.files.handed, "nor later")
    }

    func testNothingOpensOnceTheWayToFilesIsChosen() async throws {
        try await nothingOpens { $0.goesToAttach() }
    }

    func testNothingOpensUnderFilesThatAreChosen() async throws {
        try await nothingOpens { _ = $0.sheet.expect(1, from: .clipboard) }
    }

    private func nothingOpens(after way: (RoomModel) -> Void) async throws {
        gives("application/pdf", held: true)
        let (model, _) = try await enter(file())
        model.files.tap(place)
        way(model)
        gate.open()
        try await waitLoaded(model)
        try await quietWindow(0.1)
        XCTAssertNil(model.files.handed)
        XCTAssertEqual(loadedFiles.names, [])
    }

    func testNothingOpensOverAnotherPage() async throws {
        gives("application/pdf", held: true)
        let (model, _) = try await enter(file())
        model.files.tap(place)
        app.scene(.inactive)
        app.scene(.background)
        gate.open()
        try await waitLoaded(model)
        try await quietWindow(0.1)
        XCTAssertNil(model.files.handed)
        app.scene(.active)
        try await quietWindow(0.05)
        XCTAssertNil(model.files.handed, "nor later")
    }

    /// Nor what needs no copy.
    func testAVideoDoesNotOpenInTheBackground() async throws {
        gives("video/mp4", held: true)
        let (model, _) = try await enter(file())
        model.files.tap(place)
        app.scene(.inactive)
        app.scene(.background)
        gate.open()
        try await waitLoaded(model)
        try await quietWindow(0.05)
        XCTAssertNil(model.files.handed)
        app.scene(.active)
    }

    /// The copy takes its time too.
    func testACopyThatIsReadyTooLateGoes() async throws {
        gives("application/pdf")
        let (model, _) = try await enter(file())
        let copies = loadedFiles.holdCopies()
        model.files.tap(place)
        try await waitLoaded(model)
        model.acts()
        copies.open()
        try await waitUntil("made and gone") { loadedFiles.names.count == 1 && loadedFiles.copies.isEmpty }
        XCTAssertNil(model.files.handed)
    }

    func testThatThereIsNoRoomForACopyIsSaid() async throws {
        gives("application/pdf")
        loadedFiles.refuseCopies(.Storage(failure: .full))
        let (model, _) = try await enter(file())
        model.files.tap(place)
        try await waitUntil("said") { app.messages.current != nil }
        XCTAssertEqual(
            Texts.english.resolve(try said()), "Not enough disk space")
        XCTAssertFalse(log.lines.contains { $0.contains("plan") || $0.contains("secret") })
    }

    func testAFailedOneIsSaidInItsRowAndNotAgainAfterTheConnection() async throws {
        a.onDownload { _ in throw FfiError.NotConnected }
        let (model, _) = try await enter(file())
        model.files.tap(place)
        let file = try XCTUnwrap(model.file(at: place))
        let failure = DownloadState.failed(DownloadFailure(FfiError.NotConnected))
        try await waitUntil("failed") { model.files.state(of: file) == failure }
        for (revision, connection) in [(UInt64(3), Connection.connecting), (4, .online)] {
            a.set(Records.state(revision, id: "a", phase: .signedIn, connection: connection, user: "alice"))
            try a.publish()
            try await waitUntil("the connection") { app.accounts[0].state.revision == revision }
        }
        try await quietWindow(0.1)
        XCTAssertEqual(a.downloads.count, 1)
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(model.files.tap(place), .download)
        try await waitUntil("again") { a.downloads.count == 2 }
    }

    func testShareTakesTheNameThatWasGiven() async throws {
        gives("application/pdf")
        let (model, _) = try await enter(file())
        model.files.share(place)
        try await waitUntil("shared") { model.files.handed != nil }
        guard case .share? = model.files.handed?.how else { return XCTFail("not the sheet") }
        XCTAssertEqual(loadedFiles.names, ["plan.html"])
        XCTAssertNil(a.downloads[0].most, "whatever its size")
    }

    /// From the tap until the sheet is there, or will not come.
    func testWhatIsBeingSharedIsTold() async throws {
        gives("application/pdf", held: true)
        let (model, _) = try await enter(file())
        let other = FilePlace(message: "m1", number: 1)
        XCTAssertFalse(model.files.isSharing(place))
        model.files.share(place)
        XCTAssertTrue(model.files.isSharing(place))
        XCTAssertFalse(model.files.isSharing(other))
        gate.open()
        try await waitUntil("the sheet") {
            XCTAssertTrue(model.files.isSharing(place) || model.files.handed != nil, "nothing is told meanwhile")
            return model.files.handed != nil
        }
        XCTAssertFalse(model.files.isSharing(place))
        model.files.close()
        // Already there: only the copy is made. Then the person does something else.
        model.files.share(place)
        XCTAssertTrue(model.files.isSharing(place))
        model.files.goesOn()
        XCTAssertFalse(model.files.isSharing(place))
        // To open it is not to share it.
        a.onDownload { _ in throw FfiError.Timeout }
        try await publish([file("m1", "other.html", at: 1000)], in: try XCTUnwrap(a.opened.last), model, version: 60)
        model.files.share(place)
        try await waitUntil("it failed") { !model.files.isSharing(place) }
    }

    /// From the tap until its page is on screen its row is under way, and a tap ends that.
    func testWhatIsPreparedIsToldAndEndsByATap() async throws {
        gives("application/pdf")
        let (model, _) = try await enter(file())
        var said: [FileSaid] = []
        model.files.says = { said.append($0) }
        let copies = loadedFiles.holdCopies()
        for share in [false, true] {
            if share { model.files.share(place) } else { model.files.tap(place) }
            try await waitLoaded(model)
            try await waitUntil("it is prepared") { model.files.isPreparing(place) }
            XCTAssertFalse(model.files.isPreparing(FilePlace(message: "m1", number: 1)))
            XCTAssertEqual(model.files.tap(place), .cancel)
            XCTAssertFalse(model.files.isPreparing(place))
            XCTAssertEqual(said, [.sentence(L10n.mobile_error_cancelled)])
            said = []
        }
        copies.open()
        try await waitUntil("both copies are gone") { loadedFiles.names.count == 2 && loadedFiles.copies.isEmpty }
        XCTAssertNil(model.files.handed)

        for comes in [false, true] {
            model.files.tap(place)
            try await waitUntil("handed") { model.files.handed != nil }
            XCTAssertTrue(model.files.isPreparing(place), "its page is on its way")
            let number = try XCTUnwrap(model.files.handed?.number)
            model.files.hasCome(number + 1)
            XCTAssertTrue(model.files.isPreparing(place), "another one's")
            if comes {
                model.files.hasCome(number)
                XCTAssertFalse(model.files.isPreparing(place))
                model.files.close(number)
            } else {
                XCTAssertEqual(model.files.tap(place), .cancel)
            }
            XCTAssertNil(model.files.handed)
            XCTAssertFalse(model.files.isPreparing(place))
        }
        XCTAssertEqual(a.downloads.count, 1)
    }

    /// Nobody tells the row when the sheet over the viewer has come.
    func testWhatTheViewerSharesIsNotOnItsWayInTheRow() async throws {
        gives("image/png")
        let (model, _) = try await enter(file("m1", "cat.png"))
        model.files.tap(place)
        try await waitUntil("the viewer") { model.viewer != nil }
        model.files.share(place)
        try await waitUntil("handed") { model.files.handed != nil }
        XCTAssertFalse(model.files.isPreparing(place))
        model.closeOver()
    }

    func testTheEndOfTheSessionTakesAllOfIt() async throws {
        gives("application/pdf")
        let (model, _) = try await enter(file())
        let account = try XCTUnwrap(app.accounts.first { $0.id == "a" })
        model.files.tap(place)
        try await waitUntil("opened") { model.files.handed != nil }
        let file = try XCTUnwrap(model.file(at: place))
        a.set(Records.state(3, id: "a", phase: .signedOut(reason: nil)))
        try a.publish()
        try await waitUntil("closed") { !model.isCovered }
        XCTAssertNil(model.files.handed)
        XCTAssertEqual(account.downloads.state(of: file), .idle)
        try await waitUntil("the copy gone") { loadedFiles.copies.isEmpty }
    }

    func testAStartSweepsTheCopies() async throws {
        try await waitUntil("swept") { loadedFiles.swept == 1 }
    }

    // The viewer

    private func pictures(_ count: Int = 3, from first: Int = 1) -> [MessageRow] {
        (first..<first + count).map { PictureRows.message("m\($0)", Int64($0) * 1000, "p\($0).png") }
    }

    func testTheViewerLiesOverTheRoomUntilAnotherThingComes() async throws {
        gives("image/png")
        let (model, room) = try await enter()
        try await publish(pictures(), in: room, model)
        XCTAssertFalse(model.openPicture(FilePlace(message: "m9", number: 0)))
        XCTAssertTrue(model.openPicture(place))
        let first = try XCTUnwrap(model.viewer)
        XCTAssertTrue(model.isCovered)
        XCTAssertNil(model.over)
        XCTAssertFalse(model.around.isInFront())
        model.closeViewer(first.number + 1)
        XCTAssertNotNil(model.viewer)
        model.closeViewer(first.number)
        XCTAssertFalse(model.isCovered)
        XCTAssertTrue(model.around.isInFront())
        // The page under it goes.
        XCTAssertTrue(model.openPicture(place))
        XCTAssertNotEqual(model.viewer?.number, first.number)
        leave()
        XCTAssertNil(model.viewer)
    }

    func testALinkAndACallForAnotherRoomEndTheViewer() async throws {
        gives("image/png")
        let (model, room) = try await enter()
        try await publish(pictures(), in: room, model)
        XCTAssertTrue(model.openPicture(place))
        core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
        app.handleLink("rocketchat://1")
        try await waitUntil("the other room") { app.places == [.room(rid: "random")] }
        XCTAssertNil(model.viewer)
        leave()
        app.open(.room(rid: "general"))
        let again = try XCTUnwrap(app.room("general"))
        again.draw(in: Records.setting())
        try await waitUntil("open") { again.phase == .open }
        try a.opened.last?.publish(Records.timeline(pictures(), version: 900))
        try await waitUntil("drawn") { again.view.lines.contains { $0.id == "m:m1" } }
        XCTAssertTrue(again.openPicture(place))
        core.onLink { _ in .openRoom(serverId: "a", rid: "general", path: nil, messageId: nil) }
        app.handleLink("rocketchat://2")
        try await waitUntil("closed") { again.viewer == nil }
        try await waitUntil("the room is there") { app.places.last == .room(rid: "general") }
        XCTAssertEqual(app.room("general")?.isCovered, false)
    }

    func testAPageOverTheRoomEndsTheViewer() async throws {
        gives("image/png")
        let (model, room) = try await enter()
        try await publish(pictures(), in: room, model)
        XCTAssertTrue(model.openPicture(place))
        app.openRooms.covered(by: .room(rid: "general"))
        XCTAssertNotNil(model.viewer)
        app.openRooms.covered(by: .room(rid: "random"))
        XCTAssertNil(model.viewer)
    }

    func testTheMenuDoesNotLieUnderTheViewer() async throws {
        gives("image/png")
        let (model, room) = try await enter()
        try await publish(pictures(), in: room, model)
        XCTAssertTrue(model.openPicture(place))
        model.showWho("m1")
        XCTAssertNotNil(model.over)
        XCTAssertNil(model.viewer, "one thing at a time")
        XCTAssertTrue(model.openPicture(place))
        XCTAssertNil(model.over)
    }

    func testADeletedMessageDoesNotEndTheViewer() async throws {
        gives("image/png")
        let (model, room) = try await enter()
        try await publish(pictures(), in: room, model)
        XCTAssertTrue(model.openPicture(FilePlace(message: "m2", number: 0)))
        let viewer = try XCTUnwrap(model.viewer)
        try await publish([pictures()[0], pictures()[2]], in: room, model, version: 51)
        XCTAssertTrue(model.viewer === viewer)
        XCTAssertEqual(viewer.state, .gone)
        viewer.turn(.newer)
        XCTAssertEqual(viewer.picture.place.message, "m3")
        XCTAssertFalse(model.openPicture(FilePlace(message: "m2", number: 0)))
    }

    /// The pages of the room are the viewer's too.
    func testAnOlderPageComesThroughTheRoom() async throws {
        gives("image/png")
        let (model, room) = try await enter()
        let page = Gate()
        defer { page.open() }
        try await publish(pictures(2, from: 5), in: room, model, more: true)
        room.onOlder([Records.timeline(pictures(4, from: 3), version: 60)], at: page)
        XCTAssertTrue(model.openPicture(FilePlace(message: "m5", number: 0)))
        let viewer = try XCTUnwrap(model.viewer)
        XCTAssertNil(viewer.place.position)
        XCTAssertEqual(viewer.place.older, .more)
        for _ in 0..<3 { viewer.turn(.older) }
        XCTAssertEqual(viewer.place.older, .loading)
        // The list asks at the same time.
        model.loadOlder()
        page.open()
        try await waitUntil("the step is made") { viewer.picture.place.message == "m4" }
        XCTAssertEqual(room.count("older"), 1)
        XCTAssertEqual(viewer.place.position, L10n.room_timeline_image_place(all: "4", n: "2"))
    }

    func testAPageThatFailedIsSaidInTheViewer() async throws {
        gives("image/png")
        let (model, room) = try await enter()
        try await publish(pictures(2, from: 5), in: room, model, more: true)
        room.onOlder { [weak room] in
            let error = ErrorInfo(kind: .network, reason: nil)
            room?.set(Records.timeline(await self.pictures(2, from: 5), more: true, error: error, version: 60))
            throw FfiError.Network(reason: "x")
        }
        XCTAssertTrue(model.openPicture(FilePlace(message: "m5", number: 0)))
        let viewer = try XCTUnwrap(model.viewer)
        viewer.turn(.older)
        try await waitUntil("failed") { viewer.place.older == .failed }
        XCTAssertEqual(viewer.picture.place.message, "m5")
        viewer.turn(.older)
        try await waitUntil("asked again") { room.count("older") == 2 }
        try await waitUntil("failed") { viewer.place.older == .failed }
    }

    /// Under a spoiler, of an ignored author, in a quote.
    func testOnlyWhatTheRowShowsIsInTheViewersRow() async throws {
        gives("image/png")
        let ignored = Records.message(
            "m2", at: 2000, attachments: [PictureRows.image("ignored.png")], collapsed: .ignoredAuthor)
        let quoting = Records.message(
            "m3", at: 3000, attachments: [RowRecords.quote(), PictureRows.image("quoted.png", depth: 1)])
        let (model, _) = try await enter(pictures()[0], ignored, quoting, pictures()[0].with("m4", 4000))
        XCTAssertEqual(model.pictureRow().pictures.map(\.place.message), ["m1", "m4"])
        XCTAssertFalse(model.openPicture(FilePlace(message: "m2", number: 0)))
        model.showAnyway("m2")
        XCTAssertEqual(model.pictureRow().pictures.map(\.place.message), ["m1", "m2", "m4"])
        XCTAssertTrue(model.openPicture(FilePlace(message: "m3", number: 1)))
        XCTAssertEqual(model.viewer?.place.turns, [])
    }
}

extension MessageRow {
    /// The same under another id.
    fileprivate func with(_ id: String, _ ms: Int64) -> MessageRow {
        Records.message(id, at: ms, attachments: attachments)
    }
}
