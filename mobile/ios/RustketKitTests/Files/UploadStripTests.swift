import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The files of a room that are on their way, and their folders.
@MainActor
final class UploadStripTests: SendFilesTestCase {
    private let gate = Gate()

    override func tearDown() async throws {
        gate.open()
        try await super.tearDown()
    }

    /// The files are with the core, which has not sent them.
    private func waiting(_ names: String...) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open()
        try await send(names, model)
        return (model, room)
    }

    private func send(_ names: [String], _ model: RoomModel) async throws {
        try await choose(names, in: model.sheet)
        tap(model.sheet)
        try await sent(model.sheet)
        try await waitUntil("in the strip") { model.uploads.lines.map(\.name).suffix(names.count) == names[...] }
    }

    private func shows(_ model: RoomModel, _ id: String, _ shows: UploadLine.Shows?) async throws {
        try await waitUntil("shown") { model.uploads.lines.first { $0.id == id }?.shows == shows }
    }

    func testAFolderGoesWithItsRow() async throws {
        let (model, room) = try await waiting("a", "b")
        XCTAssertEqual(folders.count, 2)
        try room.upload("upload-1", .uploading, sent: 400)
        try await shows(model, "upload-1", .progress)
        XCTAssertEqual(model.uploads.lines.first?.percent, 40)
        try room.upload("upload-1", Self.network)
        try await shows(model, "upload-1", .failed)
        XCTAssertEqual(folders.count, 2, "a retry reads it again")
        try room.upload("upload-2", nil)
        try await gone(1)
        XCTAssertEqual(model.uploads.lines.map(\.id), ["upload-1"])
        model.uploads.discard("upload-1")
        try await gone()
        XCTAssertEqual(room.count("discardUpload upload-1"), 1)
        XCTAssertEqual(model.uploads.lines, [])
    }

    /// A word of progress changes the share of its file, and nothing that others are drawn from.
    func testAShareMovesByItself() async throws {
        let (model, room) = try await waiting("a", "b")
        let strip = model.uploads
        try room.upload("upload-1", .uploading, sent: 100)
        try await shows(model, "upload-1", .progress)
        let (still, first, second) = (strip.still, strip.share(of: "upload-1"), strip.share(of: "upload-2"))
        XCTAssertEqual(still.map(\.id), ["upload-1", "upload-2"])
        XCTAssertEqual(first?.percent, 10)
        try room.upload("upload-1", .uploading, sent: 400)
        try await waitUntil("more of it") { first?.percent == 40 }
        XCTAssertEqual(strip.lines.first?.percent, 40)
        XCTAssertEqual(strip.still, still)
        XCTAssertTrue(strip.share(of: "upload-1") === first)
        XCTAssertNil(second?.percent)
        try room.upload("upload-1", nil)
        try await waitUntil("one is left") { strip.still.map(\.id) == ["upload-2"] }
        XCTAssertNil(strip.share(of: "upload-1"))
    }

    /// The core was done with it before its call returned.
    func testASmallFileIsThereAtOnce() async throws {
        let (model, room) = try await open()
        room.onFileSent { [weak room] in
            try? room?.publish(uploads: [])
            // The strip hears of it first.
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
        try await choose("a", in: model.sheet)
        tap(model.sheet)
        try await sent(model.sheet)
        try await gone()
    }

    /// Before the core has told a new handle what there is, an empty list says nothing.
    func testAPageThatComesAndGoesKeepsTheFiles() async throws {
        let (_, room) = try await waiting("a")
        leave()
        detached(room, 0)
        let (_, next) = try await open()
        detached(room)
        XCTAssertEqual(next.uploads().count, 0)
        leave()
        XCTAssertEqual(folders.count, 1)
        detached(next, 0)
        try next.publish(uploads: [])
        try await gone()
        detached(next)
    }

    func testOneCallAtATime() async throws {
        let (model, room) = try await waiting("a", "b")
        let strip = model.uploads
        room.onUpload { [gate] _ in await gate.pass() }
        strip.cancel("upload-1")
        strip.cancel("upload-1")
        strip.retry("upload-1")
        XCTAssertEqual(strip.lines.map(\.isBusy), [true, false])
        strip.cancel("upload-2")
        try await waitUntil("asked") { room.count("cancelUpload upload-2") == 1 }
        XCTAssertEqual(room.count("cancelUpload upload-1"), 1)
        gate.open()
        try await gone()
        XCTAssertEqual(strip.lines, [])
        XCTAssertEqual(room.count("retryUpload upload-1"), 0)
        XCTAssertNil(strip.said, "it is not said of what the person has done")
    }

    func testARetry() async throws {
        let (model, room) = try await waiting("a")
        let strip = model.uploads
        strip.retry("upload-1")
        strip.discard("upload-1")
        XCTAssertFalse(room.calls.contains { $0.hasPrefix("retryUpload") || $0.hasPrefix("discardUpload") })
        try room.upload("upload-1", Self.network, maybe: true)
        try await shows(model, "upload-1", .failed)
        strip.cancel("upload-1")
        XCTAssertFalse(room.calls.contains { $0.hasPrefix("cancelUpload") })
        XCTAssertEqual(strip.lines.first?.behind, L10n.room_composer_upload_maybe_there)
        strip.retry("upload-1")
        try await shows(model, "upload-1", .waiting)
        try await waitUntil("no ring") { strip.lines.first?.isBusy == false }
        XCTAssertNil(strip.lines.first?.behind)
    }

    func testOneThatWaitsForTheRoomsQuestion() async throws {
        let (model, room) = try await waiting("a")
        try room.upload("upload-1", .failed(error: ErrorInfo(kind: .encryptionRequired, reason: nil)), asks: true)
        try await shows(model, "upload-1", .failed)
        XCTAssertEqual(model.uploads.lines.first?.asks, true)
        XCTAssertEqual(model.uploads.lines.first?.text(in: Records.context()), L10n.cache_waiting_ask)
        model.uploads.retry("upload-1")
        XCTAssertFalse(model.uploads.lines.first?.isBusy ?? true)
        model.uploads.discard("upload-1")
        try await gone()
    }

    func testARefusedCallLeavesTheRow() async throws {
        let (model, room) = try await waiting("a")
        room.onUpload { _ in throw FfiError.InvalidArgument(reason: "x") }
        model.uploads.cancel("upload-1")
        try await waitUntil("answered") { model.uploads.lines.first?.isBusy == false }
        XCTAssertEqual(model.uploads.lines.first?.shows, .waiting)
        XCTAssertNil(app.messages.current)
        // It ends by itself then.
        try room.upload("upload-1", nil)
        try await waitUntil("said") { model.uploads.said?.what == .sent }
        XCTAssertEqual(model.uploads.said?.text, L10n.mobile_uploads_sent)
    }

    func testTheRoomsLimitStandsInTheRow() async throws {
        let (model, room) = try await waiting("a")
        try room.upload("upload-1", .failed(error: ErrorInfo(kind: .refused(refusal: .fileTooLarge), reason: nil)))
        try await shows(model, "upload-1", .failed)
        func text() -> LocalizedText? { model.uploads.lines.first?.text(in: Records.context()) }
        XCTAssertEqual(text(), L10n.mobile_refusal_file_too_large)
        try await show(Records.header(maxBytes: 500), in: room, model)
        XCTAssertEqual(text(), L10n.room_composer_upload_too_large(max: "500 B"))
    }

    // What is told

    func testAFailureIsSaidOnceWhileThePageIsSeen() async throws {
        let (model, room) = try await waiting("a", "b", "c")
        try room.upload("upload-1", Self.network)
        try await waitUntil("said") { model.uploads.said != nil }
        let first = try XCTUnwrap(model.uploads.said)
        XCTAssertEqual(first.text, L10n.mobile_notice_upload_failed)
        try room.upload("upload-2", .uploading, sent: 10)
        try await shows(model, "upload-2", .progress)
        XCTAssertEqual(model.uploads.said, first, "once")
        try room.publish(
            uploads: room.uploads().map {
                UploadRow(
                    id: $0.id, name: $0.name, size: 1000, sent: 0, state: Self.network, asks: false, maybeSent: false)
            })
        try await waitUntil("said") { model.uploads.said?.number == first.number + 1 }
        XCTAssertEqual(model.uploads.said?.text, L10n.mobile_uploads_not_sent(count: 2))
        XCTAssertNil(app.messages.current, "the page shows it")
        model.uploads.retry("upload-1")
        try await shows(model, "upload-1", .waiting)
        try room.upload("upload-1", Self.network)
        try await waitUntil("said") { model.uploads.said?.number == first.number + 2 }
    }

    func testOnlyOfTheLastOneItIsSaidThatItIsSent() async throws {
        let (model, room) = try await waiting("a", "b", "c")
        try room.upload("upload-1", nil)
        try await waitUntil("gone") { model.uploads.lines.count == 2 }
        try await Task.sleep(for: UploadStrip.endRest * 2)
        XCTAssertNil(model.uploads.said, "two are still on their way")
        // One that has failed is not on its way.
        try room.upload("upload-2", Self.network)
        try await waitUntil("said") { model.uploads.said?.what == .notSent }
        try room.upload("upload-3", nil)
        try await waitUntil("said") { model.uploads.said?.what == .sent }
        XCTAssertEqual(model.uploads.said?.number, 2, "once")
    }

    /// The core empties the list first, and tells of the end right behind. The page is still there.
    func testNoFileOfARoomThatEndsIsSaidToBeSent() async throws {
        let (model, room) = try await waiting("a")
        try room.publish(uploads: [])
        try await waitUntil("empty") { model.uploads.lines.isEmpty }
        try room.end(.signedOut)
        try await Task.sleep(for: UploadStrip.endRest * 2)
        XCTAssertNil(model.uploads.said)
        XCTAssertEqual(app.chatInFront, Chat(rid: "general"), "else it would not be told anyway")
    }

    /// The core puts it into the list as failed again before its answer to "Retry".
    func testARetryThatFailsAtOnceIsAnotherFailure() async throws {
        let (model, room) = try await waiting("a")
        try room.upload("upload-1", Self.network)
        try await waitUntil("said") { model.uploads.said?.number == 1 }
        room.retriesFail()
        model.uploads.retry("upload-1")
        try await waitUntil("said") { model.uploads.said?.number == 2 }
        try await waitUntil("no ring") { model.uploads.lines.first?.isBusy == false }
        XCTAssertEqual(model.uploads.said?.number, 2)
    }

    func testInTheBackgroundNothingIsSaid() async throws {
        let (model, room) = try await waiting("a")
        app.scene(.inactive)
        try room.upload("upload-1", Self.network)
        try await shows(model, "upload-1", .failed)
        XCTAssertNil(model.uploads.said)
    }

    func testUnderAnOpenSheetNothingIsSaid() async throws {
        let (model, room) = try await waiting("a", "b")
        try await choose("c", in: model.sheet)
        try room.upload("upload-1", Self.network)
        try await shows(model, "upload-1", .failed)
        XCTAssertNil(model.uploads.said)
        XCTAssertTrue(model.sheet.close())
        XCTAssertEqual(model.uploads.said, UploadSaid(number: 1, what: .notSent, count: 1), "now it can be heard")
        try room.upload("upload-2", Self.network)
        try await waitUntil("said") { model.uploads.said?.number == 2 }
        XCTAssertEqual(model.uploads.said?.count, 1, "not the first one again")
        XCTAssertNil(app.messages.current)
    }

    func testWhatFailsUnderSomethingIsToldOnceAfterwards() async throws {
        let (model, room) = try await waiting("a", "b", "c", "d")
        let covers: [(what: String, set: (Bool) -> Void)] = [
            ("a page of the system", { model.isUnderSystem = $0 }),
            ("another app", { [app] in app?.scene($0 ? .inactive : .active) }),
        ]
        let strip = model.uploads
        for (number, cover) in covers.enumerated() {
            cover.set(true)
            for id in ["upload-1", "upload-2", "upload-3"] {
                try room.upload(id, Self.network)
                try await shows(model, id, .failed)
            }
            // It goes out again by itself.
            try room.upload("upload-3", .uploading, sent: 10)
            try await shows(model, "upload-3", .progress)
            XCTAssertEqual(strip.said?.number ?? 0, number, "\(cover.what): nobody hears it")
            cover.set(false)
            try await waitUntil("\(cover.what): told") { strip.said?.number == number + 1 }
            XCTAssertEqual(strip.said?.count, 2, cover.what)
            model.isUnderSystem = true
            model.isUnderSystem = false
            XCTAssertEqual(strip.said?.number, number + 1, "\(cover.what): told again")
            for id in ["upload-1", "upload-2", "upload-3"] {
                try room.upload(id, .waiting)
                try await shows(model, id, .waiting)
            }
        }
        XCTAssertNil(app.messages.current, "by another voice too")
    }

    /// By a link: the strip is not seen again.
    func testARoomThatIsLeftBeforeItsFailureWasTold() async throws {
        let (model, room) = try await waiting("a")
        model.isUnderSystem = true
        try room.upload("upload-1", Self.network)
        try await shows(model, "upload-1", .failed)
        XCTAssertNil(app.messages.current)
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")])
        XCTAssertEqual(app.messages.current?.button, L10n.mobile_notice_show)
        XCTAssertNil(model.uploads.said)
        model.isUnderSystem = false
        XCTAssertNil(model.uploads.said, "told twice")
    }

    /// Under another page a message says it, with the way to the room.
    func testAFailureUnderAnotherPage() async throws {
        let (model, room) = try await waiting("a", "b")
        app.navigator.path = HomePath(
            server: "a", places: [.chat(Chat(rid: "general")), .chat(Chat(rid: "general", thread: "t1"))])
        try room.upload("upload-1", Self.network)
        try await waitUntil("told") { app.messages.current != nil }
        let message = try XCTUnwrap(app.messages.current)
        XCTAssertEqual(message.button, L10n.mobile_notice_show)
        XCTAssertNil(model.uploads.said)
        app.setPath([.chat(Chat(rid: "general"))], for: "a")
        XCTAssertTrue(app.chatInFront == Chat(rid: "general"))
        XCTAssertNil(model.uploads.said, "the message has told it")
        app.navigator.path = HomePath(
            server: "a", places: [.chat(Chat(rid: "general")), .chat(Chat(rid: "general", thread: "t1"))])
        try room.upload("upload-2", Self.network)
        try await shows(model, "upload-2", .failed)
        XCTAssertEqual(app.messages.current, message)
        app.messages.close(message.id)
        XCTAssertNil(app.messages.current, "one way to one room is enough")
    }

    /// As long as a file is there the handle stays, and the core gives no notice then.
    func testAFailureOfAPageThatWasLeft() async throws {
        let (_, room) = try await waiting("a", "b")
        leave()
        detached(room, 0)
        try room.upload("upload-1", nil)
        try await gone(1)
        XCTAssertNil(app.messages.current)
        try room.upload("upload-2", Self.network)
        try await waitUntil("told") { app.messages.current != nil }
        detached(room, 0)
        XCTAssertEqual(folders.count, 1, "it can be tried again")
        // The next page shows it and says nothing of it.
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        let (model, next) = try await open()
        detached(room)
        try next.publish(uploads: room.uploads())
        try await shows(model, "upload-2", .failed)
        XCTAssertNil(model.uploads.said)
        XCTAssertNil(app.messages.current)
        model.uploads.discard("upload-2")
        try await gone()
    }

    func testACallThatIsUnderWayWhenThePageGoes() async throws {
        let (model, room) = try await waiting("a")
        try room.upload("upload-1", Self.network)
        try await shows(model, "upload-1", .failed)
        room.onUpload { [gate] _ in await gate.pass() }
        model.uploads.retry("upload-1")
        try await waitUntil("asked") { room.count("retryUpload upload-1") == 1 }
        leave()
        detached(room, 0)
        gate.open()
        try await waitUntil("waits") { room.uploads().first?.state == .waiting }
        try room.upload("upload-1", nil)
        try await gone()
        try await waitUntil("let go of") { room.count("detach") == 1 }
    }

    func testARoomThatWasLeftAndIsGone() async throws {
        let (_, room) = try await waiting("a")
        leave()
        // As the core: the lists are empty before the handle hears of the end.
        try room.publish(uploads: [])
        try room.end(.gone)
        try await gone()
        detached(room)
    }

    /// What had failed before a page came is no news.
    func testAPageThatFindsAFailedOne() async throws {
        let (model, room) = try await open()
        let failed = UploadRow(
            id: "upload-9", name: "a", size: 1000, sent: 0, state: Self.network, asks: false, maybeSent: false)
        try room.publish(uploads: [failed])
        try await shows(model, "upload-9", .failed)
        XCTAssertNil(model.uploads.said)
        XCTAssertNil(app.messages.current)
    }

    func testTheEndOfTheAppWaitsForTheFolders() async throws {
        try await closeInTime(app)
        let held = HeldOutgoing(disk: OutgoingFolder(folder))
        outgoing = held
        try await start()
        let model = try await open().model
        try await choose("a", in: model.sheet)
        let ended = FakeLog()
        let close = Task { [app] in
            await app!.close()
            ended.write("closed")
        }
        try await waitUntil("the sheet empty") { !model.sheet.isOpen }
        try await quietWindow(0.2)
        XCTAssertEqual(ended.lines, [])
        held.gate.open()
        try await FakeLife.returns("the close") { await close.value }
        XCTAssertEqual(folders.count, 0)
        app = nil
    }

    func testTheEndOfTheAppLetsGoOfAll() async throws {
        let (_, room) = try await waiting("a")
        leave()
        detached(room, 0)
        try await closeInTime(app)
        detached(room)
        XCTAssertEqual(folders.count, 0)
        app = nil
    }

    func testNothingOfAFileIsPrinted() async throws {
        let (model, _) = try await waiting("secret-name")
        var printed = log.lines.joined()
        for value in [model.uploads, model.uploads.lines] as [Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("secret-"))
    }
}
