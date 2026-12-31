import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The viewer in a room of a whole app: what happens under it, and what it leaves behind.
@MainActor
final class RoomViewerTests: WritingAppTestCase {
    private let gate = Gate()
    private var pages: [LargePictures<String>] = []

    override func setUp() async throws {
        rowPictures = PictureLoader(clock: clock.model, .messages(size: \.utf8.count) { _, _ in "small" })
        try await super.setUp()
    }

    override func tearDown() async throws {
        gate.open()
        pages = []
        try await super.tearDown()
    }

    private func gives(_ type: String = "image/png", held: Bool = false, but broken: String? = nil) {
        a.onDownload { [loadedFiles, gate] ask in
            if held { await gate.pass() }
            if let broken, ask.url.hasSuffix(broken) { throw FfiError.Network(reason: "x") }
            let path = "/core/" + (ask.url as NSString).lastPathComponent
            loadedFiles[path] = LoadedBytes.of(type)
            return DownloadedFile(path: path, contentType: type, size: 10)
        }
    }

    private func at(_ number: Int) -> FilePlace { FilePlace(message: "m\(number)", number: 0) }

    private func pictures(_ numbers: Int...) -> [MessageRow] {
        numbers.map { PictureRows.message("m\($0)", Int64($0) * 1000, "p\($0).png") }
    }

    private func document() -> MessageRow {
        Records.message("m1", at: 1000, attachments: [RowRecords.file(name: "plan.pdf", media: .other)])
    }

    private func enter(
        _ rows: [MessageRow], more: Bool = false, from: Int64? = nil
    ) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open()
        model.draw(in: Records.setting())
        try await publish(rows, in: room, model, 50, more: more, from: from)
        return (model, room)
    }

    private func publish(
        _ rows: [MessageRow], in room: FakeRoom, _ model: RoomModel, _ version: UInt64, epoch: UInt64 = 1,
        more: Bool = false, from: Int64? = nil
    ) async throws {
        try room.publish(Records.timeline(rows, epoch: epoch, more: more, version: version, from: from))
        try await drawn(rows, model, version)
    }

    private func drawn(_ rows: [MessageRow], _ model: RoomModel, _ version: UInt64) async throws {
        try await waitUntil("drawn") {
            model.view.lines.filter(\.isMessage).map(\.id) == rows.map { "m:\($0.id)" }
                && model.newest?.version == version
        }
    }

    private func view(_ number: Int, in model: RoomModel) throws -> ViewerModel {
        XCTAssertTrue(model.openPicture(at(number)))
        return try XCTUnwrap(model.viewer)
    }

    /// As its page does.
    private func page(
        _ viewer: ViewerModel, _ decode: @escaping LargePictures<String>.Decode = { path, _ in path }
    ) -> LargePictures<String> {
        let page = LargePictures<String>(of: viewer, rows: nil, server: "a", decode: decode)
        pages.append(page)
        return page
    }

    private func waitMade(_ page: LargePictures<String>, _ viewer: ViewerModel, line: UInt = #line) async throws {
        try await waitUntil("made, line \(line)") { page.large(viewer.picture) != nil }
    }

    private func waitLoaded(_ number: Int, _ model: RoomModel) async throws {
        let file = try XCTUnwrap(model.file(at: at(number)))
        try await waitUntil("loaded") { model.files.account.downloads.isThere(file) }
        try await quietWindow(0.05)
    }

    private func toBackground() {
        app.scene(.inactive)
        app.scene(.background)
    }

    // The way

    /// After a long pause the room begins anew with its end, and an old picture is still looked at.
    func testATimelineThatBeginsAnewKeepsThePlace() async throws {
        gives()
        let (model, room) = try await enter(pictures(1, 2, 3, 4))
        let viewer = try view(1, in: model)
        try await publish(pictures(4), in: room, model, 60, epoch: 2, more: true, from: 4000)
        XCTAssertFalse(viewer.place.isGone)
        let page = Records.timeline(pictures(2, 3, 4), epoch: 2, more: true, version: 70, from: 2000)
        room.onOlder { [weak room] in
            try room?.publish(page)
            return true
        }
        viewer.turn(.older)
        try await drawn(pictures(2, 3, 4), model, 70)
        try await quietWindow(0.05)
        XCTAssertEqual(viewer.picture.title, "p1.png", "all of the page are newer")
        viewer.turn(.newer)
        XCTAssertEqual(viewer.picture.title, "p2.png")
    }

    func testTheOnlyLoadedOneIsDeletedAndAPageComes() async throws {
        gives()
        let (model, room) = try await enter(pictures(5), more: true, from: 5000)
        let viewer = try view(5, in: model)
        try await publish([], in: room, model, 60, more: true, from: 5000)
        XCTAssertEqual(viewer.state, .gone)
        let page = Records.timeline(pictures(1, 2), version: 70)
        room.onOlder { [weak room] in
            try room?.publish(page)
            return true
        }
        viewer.turn(.older)
        try await waitUntil("the step is made") { viewer.picture.title == "p2.png" }
    }

    /// A thread's first message is on its page before the older replies are, and is none of its rows.
    func testInAThreadTheOlderRepliesComeBehindItsFirstMessage() async throws {
        gives()
        let (model, room) = try await open(thread: "m1")
        model.draw(in: Records.setting())
        // Another revision than that of the first message with which a fake room opens.
        let parent = PictureRows.message("m1", 1000, "p1.png", revision: 9)
        let thread = Records.thread("m1", parent: parent, replies: 3)
        func show(_ rows: [MessageRow], _ version: UInt64, more: Bool, from: Int64?) async throws {
            try room.publish(Records.timeline(rows, more: more, version: version, from: from, thread: thread))
            try await drawn(pictures(1) + rows, model, version)
        }
        try await show(pictures(4), 60, more: true, from: 4000)
        let viewer = try view(4, in: model)
        let page = Records.timeline(pictures(2, 4), version: 70, thread: thread)
        room.onOlder { [weak room] in
            try room?.publish(page)
            return true
        }
        viewer.turn(.older)
        try await waitUntil("the reply before it") { viewer.picture.title == "p2.png" }
        // Whether that was all is known only once the page is answered.
        viewer.turn(.older)
        try await waitUntil("the first message") { viewer.picture.title == "p1.png" }
        try await show(pictures(2, 4), 80, more: false, from: nil)
        XCTAssertFalse(viewer.place.isGone, "the first message counts as deleted")
        viewer.turn(.newer)
        XCTAssertEqual(viewer.picture.title, "p2.png")
    }

    /// Nobody knows from when on the messages are loaded.
    func testOneThatMayOnlyNotBeLoadedIsNotGone() async throws {
        gives()
        let (model, room) = try await enter(pictures(1, 2), more: true)
        let viewer = try view(1, in: model)
        try await publish(pictures(2), in: room, model, 60, epoch: 2, more: true)
        XCTAssertFalse(viewer.place.isGone)
    }

    /// One in a quote has no row that would say so.
    func testAPictureThatIsCutOutOfItsMessageIsGoneAlsoAlone() async throws {
        gives()
        func quoting(_ names: String...) -> [MessageRow] {
            let quoted = names.map { PictureRows.image($0, depth: 1) }
            return [Records.message("m1", at: 1000, revision: 9, attachments: [RowRecords.quote()] + quoted)]
        }
        let (model, room) = try await enter(quoting("a.png", "b.png"))
        XCTAssertTrue(model.openPicture(FilePlace(message: "m1", number: 2)))
        let viewer = try XCTUnwrap(model.viewer)
        try await publish(quoting("b.png"), in: room, model, 60)
        XCTAssertFalse(viewer.place.isGone, "under another number")
        try await publish(quoting("a.png", "c.png"), in: room, model, 70)
        XCTAssertEqual(viewer.state, .gone)
        XCTAssertEqual(viewer.picture.title, "b.png")
    }

    func testTheViewerDoesNotOpenAtADeletedOne() async throws {
        gives()
        let (model, room) = try await enter(pictures(1, 2))
        try room.publish(Records.timeline(pictures(2), version: 60))
        // The core has said it, and the row may be drawn still.
        try await waitUntil("the newest") { model.newest?.version == 60 }
        XCTAssertFalse(model.openPicture(at(1)))
        XCTAssertNil(model.viewer)
        XCTAssertNotNil(app.messages.current)
    }

    // "Share"

    func testTheSheetOfAnotherPictureDoesNotCome() async throws {
        gives(held: true)
        let (model, _) = try await enter(pictures(1, 2, 3))
        let viewer = try view(2, in: model)
        model.files.share(viewer.picture.place)
        viewer.turn(.older)
        gate.open()
        try await waitLoaded(2, model)
        XCTAssertNil(model.files.handed)
        // Nor when its copy takes longer than the swipe.
        let copies = loadedFiles.holdCopies()
        model.files.share(viewer.picture.place)
        viewer.turn(.newer)
        copies.open()
        try await waitUntil("made and gone") { loadedFiles.names.count == 1 && loadedFiles.copies.isEmpty }
        XCTAssertNil(model.files.handed)
        model.files.share(viewer.picture.place)
        try await waitUntil("shared") { model.files.handed?.place == at(2) }
    }

    func testThePictureOfTheViewerIsSharedAlsoWhenItIsNotLoaded() async throws {
        gives(held: true)
        let (model, room) = try await enter(pictures(1, 2, 3, 4))
        let viewer = try view(1, in: model)
        try await publish(pictures(4), in: room, model, 60, epoch: 2, more: true, from: 4000)
        XCTAssertNil(model.file(at: at(1)))
        model.files.share(viewer.picture.place)
        gate.open()
        try await waitUntil("shared") { model.files.handed != nil }
        model.files.close()
        // It is there now.
        model.files.share(viewer.picture.place)
        try await waitUntil("shared") { model.files.handed != nil }
        XCTAssertEqual(loadedFiles.names, ["p1.png", "p1.png"])
    }

    /// Of a message that has other files left.
    func testOneThatIsCutOutIsNotShared() async throws {
        gives()
        let (model, room) = try await enter([PictureRows.message("m1", 1000, "a.png", "b.png")])
        let viewer = try view(1, in: model)
        try await publish([PictureRows.message("m1", 1000, "b.png", revision: 2)], in: room, model, 60)
        XCTAssertEqual(viewer.state, .gone)
        model.files.share(viewer.picture.place)
        try await quietWindow(0.05)
        XCTAssertEqual(loadedFiles.names, [])
    }

    /// An edit gives the number of a file to another one while the file is loaded.
    func testAnotherFileUnderTheNumberIsNotOpened() async throws {
        gives("video/mp4", held: true)
        func files(_ names: String..., revision: UInt64) -> MessageRow {
            Records.message(
                "m1", at: 1000, revision: revision,
                attachments: names.map { RowRecords.file(name: $0, media: .other, url: "/file-upload/\($0)") })
        }
        let (model, room) = try await enter([files("a.bin", "b.bin", revision: 1)])
        model.files.tap(at(1))
        try await publish([files("b.bin", revision: 2)], in: room, model, 60)
        gate.open()
        try await quietWindow(0.1)
        XCTAssertNil(model.files.handed)
        XCTAssertEqual(a.downloads.count, 1)
    }

    /// Its key is lost, and the number is another file's now.
    func testAnotherFileUnderTheNumberIsNotLoadedForALostKey() async throws {
        a.onDownload { [gate] _ in
            await gate.pass()
            throw FfiError.Refused(refusal: .fileKeyMissing)
        }
        let (model, room) = try await enter([PictureRows.message("m1", 1000, "a.png", "b.png")])
        model.files.share(at(1))
        try await publish([PictureRows.message("m1", 1000, "b.png", revision: 2)], in: room, model, 60)
        gate.open()
        try await quietWindow(0.1)
        XCTAssertEqual(a.downloads.map { ($0.url as NSString).lastPathComponent }, ["a.png"])
    }

    // What lies over the room

    func testAMessageThatFailedUnderTheViewerIsToldWhenItCloses() async throws {
        gives()
        let (model, room) = try await enter(pictures(1) + [sending("own")])
        _ = try view(1, in: model)
        try await publish(pictures(1) + [failed("own")], in: room, model, 60)
        try await quietWindow(0.05)
        XCTAssertNil(model.writing.said)
        model.closeViewer()
        try await waitUntil("said") { model.writing.said != nil }
    }

    /// They are read again without anything else that happens.
    func testTheMessagesAreInFrontOnceTheViewerIsClosed() async throws {
        gives()
        let (model, _) = try await enter(pictures(1))
        model.reading.listChanged(
            ListOnScreen(isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: false))
        XCTAssertTrue(model.reading.showsAll)
        _ = try view(1, in: model)
        XCTAssertFalse(model.reading.showsAll)
        model.closeViewer()
        XCTAssertTrue(model.reading.showsAll)
    }

    func testTheAppKnowsThatTheRoomIsCovered() async throws {
        gives()
        let (model, _) = try await enter(pictures(1))
        XCTAssertFalse(app.isRoomCovered)
        _ = try view(1, in: model)
        XCTAssertTrue(app.isRoomCovered)
        model.closeViewer()
        XCTAssertFalse(app.isRoomCovered)
    }

    /// However the page goes, the sheet that was to come over it does not cover the room any more.
    func testTheSheetGoesWithTheViewer() async throws {
        gives()
        let (model, _) = try await enter(pictures(1))
        for number in [nil, 0] {
            let viewer = try view(1, in: model)
            model.files.share(at(1))
            try await waitUntil("shared") { model.files.handed != nil }
            model.closeViewer(viewer.number + 1)
            XCTAssertNotNil(model.files.handed, "another one's page takes it")
            model.closeViewer(number.map { viewer.number + $0 })
            XCTAssertNil(model.files.handed)
            XCTAssertFalse(model.isCovered || app.isRoomCovered)
            try await waitUntil("no copy") { loadedFiles.copies.isEmpty }
        }
    }

    /// One thing lies over a room.
    func testAPersonsCardAndTheViewerAreNeverThereTogether() async throws {
        gives()
        let (model, _) = try await enter(pictures(1))
        _ = try view(1, in: model)
        app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNotNil(app.people?.over)
        XCTAssertNil(model.viewer)
        XCTAssertFalse(model.openPicture(at(1)))
        XCTAssertNil(model.viewer)
        app.people?.closeOver()
        XCTAssertFalse(app.isRoomCovered)
        XCTAssertTrue(model.openPicture(at(1)))
    }

    /// It waits, as under any other page.
    func testTheQuestionOfAnEditDoesNotComeOverTheViewer() async throws {
        gives()
        let own = Records.message("own", at: 9000, body: RowRecords.plain("old"), mine: true)
        let (model, _) = try await enter(pictures(1) + [own])
        model.edit("own")
        try await waitUntil("the edit") { model.writing.edit.isOpen }
        model.writing.edit.typed("new", base: model.writing.edit.version, withWord: nil)
        _ = try view(1, in: model)
        model.endEdit()
        XCTAssertNotNil(model.writing.edit.question)
        XCTAssertNil(model.over)
        model.closeViewer()
        XCTAssertNotNil(model.over)
        model.closeOver()
    }

    func testALinkToTheSameRoomEndsTheFile() async throws {
        gives("video/mp4")
        let (model, _) = try await enter([document()])
        model.files.tap(at(1))
        try await waitUntil("opened") { model.files.handed != nil }
        core.onLink { _ in .openRoom(serverId: "a", rid: "general", path: nil, messageId: nil) }
        app.handleLink("rocketchat://1")
        try await waitUntil("closed") { model.files.handed == nil }
    }

    // What was to be opened

    func testAFileOpensNothingAfterAnotherPage() async throws {
        gives("video/mp4", held: true)
        let (model, _) = try await enter([document()])
        model.files.tap(at(1))
        app.openRooms.covered(by: .room(rid: "random"))
        app.openRooms.covered(by: .room(rid: "general"))
        gate.open()
        try await waitLoaded(1, model)
        XCTAssertNil(model.files.handed)
    }

    func testAFileOpensNothingAfterThePictureOrUnderTheMenu() async throws {
        gives("video/mp4", held: true)
        let (model, _) = try await enter([document()] + pictures(2, 3))
        model.files.tap(at(1))
        _ = try view(2, in: model)
        model.closeViewer()
        gate.open()
        try await waitLoaded(1, model)
        XCTAssertNil(model.files.handed)
        model.reading.menu(isOpen: true)
        model.files.tap(at(1))
        try await quietWindow(0.05)
        XCTAssertNil(model.files.handed)
        model.reading.menu(isOpen: false)
    }

    func testAFailedOneIsNotOpenedByAnotherAsker() async throws {
        a.onDownload { _ in throw FfiError.NotConnected }
        let (model, _) = try await enter([document()])
        model.files.tap(at(1))
        let file = try XCTUnwrap(model.file(at: at(1)))
        let downloads = model.files.account.downloads
        try await waitUntil("failed") { if case .failed = downloads.state(of: file) { true } else { false } }
        gives("video/mp4")
        downloads.start(file)
        try await waitLoaded(1, model)
        XCTAssertNil(model.files.handed)
    }

    func testAFailedCopyThatNobodyWaitsForIsNotSaid() async throws {
        gives("application/pdf")
        loadedFiles.refuseCopies(.Storage(failure: .full))
        let copies = loadedFiles.holdCopies()
        let (model, _) = try await enter([document()])
        model.files.tap(at(1))
        try await waitLoaded(1, model)
        model.acts()
        copies.open()
        try await quietWindow(0.1)
        XCTAssertNil(app.messages.current)
    }

    /// The viewer says it itself, once: until the person does something, and of this picture alone.
    func testAFailedCopyIsSaidInTheViewer() async throws {
        gives()
        loadedFiles.refuseCopies(.Storage(failure: .full))
        let (model, _) = try await enter(pictures(1, 2))
        let viewer = try view(2, in: model)
        func fails() async throws {
            model.files.share(viewer.picture.place)
            try await waitUntil("said") { viewer.notShared != nil }
            XCTAssertEqual(viewer.notShared.map(Texts.english.resolve), "Not enough disk space")
            XCTAssertFalse(model.files.isSharing(viewer.picture.place))
        }
        try await fails()
        viewer.stays()
        XCTAssertNil(viewer.notShared)
        try await fails()
        viewer.turn(.older)
        XCTAssertNil(viewer.notShared)
        viewer.turn(.newer)
        XCTAssertNil(viewer.notShared)
        try await fails()
        // Of a viewer that has gone meanwhile nobody waits for it.
        let copies = loadedFiles.holdCopies()
        model.files.share(viewer.picture.place)
        try await waitUntil("on its way") { model.files.isSharing(viewer.picture.place) }
        try await quietWindow(0.05)
        model.closeViewer()
        copies.open()
        try await quietWindow(0.1)
        XCTAssertNil(app.messages.current)
    }

    // What is loaded and held

    /// Without a smaller picture the row draws the file itself. The core has it on the disk by its address and its name:
    /// the viewer and "Share" ask with the same ones, so the server is asked once.
    func testTheRowLoadsTheWholeFileAsTheViewerDoes() async throws {
        gives()
        let address = "\(RowRecords.server)/file-upload/9/p1.png"
        let whole = RowRecords.image(name: "my p1.png", size: 10, url: address, fullUrl: address)
        let (model, _) = try await enter([Records.message("m1", at: 1000, attachments: [whole])])
        let row = RowPictures<String>()
        let looks = RowValue(try XCTUnwrap(model.newest?.row("m1")), in: RowRecords.context()).face(startsGroup: true)
            .pictures
        try await waitUntil("the row's") {
            row.shown(looks, from: rowPictures, server: "a", scale: 1) == [.bitmap]
        }
        _ = try view(1, in: model)
        try await waitLoaded(1, model)
        XCTAssertEqual(a.assets, [])
        XCTAssertEqual(a.downloads.map(\.url), [address, address])
        XCTAssertEqual(a.downloads.map(\.name), ["my p1.png", "my p1.png"])
        XCTAssertEqual(a.downloads.first?.most, 8 << 20)
    }

    /// The row's picture needs no disk.
    func testAFullDiskTakesNoPictureFromARow() async throws {
        a.onDownload { _ in throw FfiError.Storage(failure: .full) }
        a.onAsset { Records.asset($0) }
        let look = PictureLook(
            number: 0, address: "/x", original: "/x", type: nil, name: "x.png",
            place: PicturePlace(width: 100, height: 100))
        let row = RowPictures<String>()
        try await waitUntil("the picture") {
            row.shown([look!], from: rowPictures, server: "a", scale: 1) == [.bitmap]
        }
        XCTAssertEqual(a.assets, ["/x"])
    }

    /// The loader of the rows empties its memory in the background, and the viewer has not asked it since.
    func testTheSmallOneOfTheRowIsKeptInTheBackground() async throws {
        gives(held: true)
        a.onAsset { Records.asset($0) }
        let (model, _) = try await enter(pictures(1))
        let viewer = try view(1, in: model)
        let rows = try XCTUnwrap(rowPictures)
        let page = LargePictures<String>(of: viewer, rows: rows, server: "a") { path, _ in path }
        pages.append(page)
        XCTAssertNil(page.small(viewer.picture))
        let row = UUID()
        _ = rows.ask(server: "a", address: try XCTUnwrap(viewer.picture.look).address, pixels: 10, for: row)
        try await waitUntil("in the row") { page.small(viewer.picture) != nil }
        rows.leave(row)
        toBackground()
        XCTAssertNil(rows.kept(server: "a", address: try XCTUnwrap(viewer.picture.look).address))
        XCTAssertEqual(page.small(viewer.picture), "small")
        app.scene(.active)
    }

    func testAClosedViewerGivesUpItsNeighbour() async throws {
        a.onDownload { [loadedFiles, gate] ask in
            if ask.url.hasSuffix("p1.png") { await gate.pass() }
            let path = "/core/" + (ask.url as NSString).lastPathComponent
            loadedFiles[path] = PictureBytes.png(frames: nil)
            return DownloadedFile(path: path, contentType: "image/png", size: 10)
        }
        let (model, _) = try await enter(pictures(1, 2, 3))
        let viewer = try view(3, in: model)
        let large = page(viewer)
        viewer.turn(.older)
        try await waitMade(large, viewer)
        let next = try XCTUnwrap(model.file(at: at(1)))
        let downloads = model.files.account.downloads
        try await waitUntil("the neighbour") { downloads.state(of: next) != .idle }
        model.closeViewer()
        XCTAssertEqual(downloads.state(of: next), .idle)
    }

    func testTheLargeOneComesBackAfterAWarning() async throws {
        gives()
        let (model, _) = try await enter(pictures(1, 2, 3))
        let viewer = try view(1, in: model)
        let large = page(viewer)
        try await waitMade(large, viewer)
        app.memoryIsShort()
        XCTAssertNil(large.large(viewer.picture))
        viewer.turn(.newer)
        try await waitMade(large, viewer)
        app.memoryIsShort()
        XCTAssertNil(large.large(viewer.picture))
        toBackground()
        app.scene(.active)
        try await waitMade(large, viewer)
    }

    /// Once by itself for each picture, and with the same limit.
    func testAFileThatIsGoneIsAskedForAgain() async throws {
        gives()
        let (model, _) = try await enter(pictures(1, 2))
        let viewer = try view(1, in: model)
        let large = page(viewer)
        for number in 1...2 {
            try await waitMade(large, viewer)
            toBackground()
            loadedFiles["/core/p\(number).png"] = nil
            app.scene(.active)
            try await waitUntil("asked again") { a.downloads.count == 2 * number }
            try await waitMade(large, viewer)
            viewer.turn(.newer)
        }
        XCTAssertEqual(a.downloads.map(\.most), Array(repeating: ViewerModel.most, count: 4))
    }

    func testOneThatGoesWhileItIsMadeIsAskedForAgain() async throws {
        gives()
        let (model, _) = try await enter(pictures(1))
        let viewer = try view(1, in: model)
        let tries = Tally()
        let large = page(viewer) { [loadedFiles] path, _ in
            tries.add()
            if tries.value > 1 { return path }
            loadedFiles[path] = nil
            return nil
        }
        try await waitMade(large, viewer)
        XCTAssertEqual(a.downloads.count, 2)
    }

    /// Also those that lie over nothing.
    func testNoCopyOutlivesTheSession() async throws {
        let (model, _) = try await enter([document()])
        loadedFiles["/core/a"] = Data([1])
        _ = try await model.files.account.copies.make(LocalFile(path: "/core/a", type: nil, bytes: 1), as: "a")
        XCTAssertEqual(loadedFiles.copies.count, 1)
        a.set(Records.state(3, id: "a", phase: .signedOut(reason: nil)))
        try a.publish()
        try await waitUntil("gone") { loadedFiles.copies.isEmpty }
    }
}
