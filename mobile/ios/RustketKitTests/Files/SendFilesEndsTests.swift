import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Files whose page, thread or session has gone.
@MainActor
final class SendFilesEndsTests: SendFilesTestCase {
    private let gate = Gate()

    override func tearDown() async throws {
        gate.open()
        try await super.tearDown()
    }

    private func send(_ names: String..., in model: RoomModel) async throws {
        try await choose(names, in: model.sheet)
        tap(model.sheet)
        try await sent(model.sheet)
    }

    private func fails(_ id: String, in room: FakeRoom, _ model: RoomModel, maybe: Bool = false) async throws {
        try room.upload(id, Self.network, maybe: maybe)
        try await waitUntil("failed") { model.uploads.lines.first { $0.id == id }?.shows == .failed }
    }

    /// The core's state is not here yet, or none of them has reached the core.
    func testTheAppKnowsOfASheetThatSends() async throws {
        let (model, room) = try await open()
        try await choose("a", "b", in: model.sheet)
        room.onFile { [gate] _ in await gate.pass() }
        tap(model.sheet)
        XCTAssertTrue(app.hasUploads)
        let over = FakeLog()
        let wait = Task { [app] in
            await app!.uploadsAreOver()
            over.write("over")
        }
        try await waitUntil("asked") { room.files.count == 1 }
        XCTAssertEqual(over.lines, [])
        // As the core, whose state says so before its answer.
        a.set(uploads: 2)
        gate.open()
        try await sent(model.sheet)
        XCTAssertTrue(app.hasUploads, "nobody has told of the state")
        a.set(uploads: 0)
        try a.publish()
        try await FakeLife.returns("over") { await wait.value }
        try room.publish(uploads: [])
    }

    /// It may have arrived, and its message comes by itself.
    func testAFailedOneThatArrivesWithoutItsPage() async throws {
        let (model, room) = try await open()
        try await send("a", in: model)
        try await fails("upload-1", in: room, model, maybe: true)
        leave()
        detached(room, 0)
        try room.publish(uploads: [])
        try await gone()
        XCTAssertEqual(account.lostTexts(), [], "it is sent")
        detached(room)
    }

    /// The core tells of the end, and no list of the thread comes any more.
    func testAThreadThatGoesWithoutItsPage() async throws {
        let (model, room) = try await open(thread: "t1")
        try await send("a", in: model)
        leave()
        try room.end(.threadGone)
        try await gone()
        XCTAssertEqual(account.lostTexts(), [])
        detached(room)
    }

    /// Of another room, though nothing of it stands in this one's list.
    func testTheFilesOfOtherRoomsStay() async throws {
        let (thread, room) = try await open(thread: "t1")
        try await send("a", in: thread)
        try await fails("upload-1", in: room, thread)
        leave()
        let (general, next) = try await open()
        try next.publish(uploads: [])
        try await waitUntil("listed") { general.newest != nil }
        next.onFile { _ in throw FfiError.Refused(refusal: .tooManyUploads) }
        try await send("b", in: general)
        next.onFile { _ in }
        try await rested(general.sheet)
        tap(general.sheet)
        try await sent(general.sheet)
        try next.upload("upload-2", nil)
        try await gone(1)
        XCTAssertEqual(account.lostTexts(), [.files])
        // Nor does the end of a thread take those of its room.
        try await choose("c", in: general.sheet)
        tap(general.sheet)
        try await sent(general.sheet)
        XCTAssertEqual(folders.count, 2)
        try room.end(.threadGone)
        try await gone(1)
        try next.publish(uploads: [])
        try await gone()
    }

    func testTheEndOfOneRoomTakesNoFileOfAnother() async throws {
        let (general, room) = try await open()
        try await send("a", in: general)
        leave()
        let (random, other) = try await open(rid: "random")
        // Else both have the same id, which the core never gives twice.
        other.onFile { _ in throw FfiError.Refused(refusal: .tooManyUploads) }
        try await send("b", in: random)
        other.onFile { _ in }
        try await rested(random.sheet)
        tap(random.sheet)
        try await sent(random.sheet)
        XCTAssertEqual(folders.count, 2)
        try other.publish(uploads: [])
        try other.end(.gone)
        try await gone(1)
        try await waitUntil("closed") { random.phase != .open }
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(folders.count, 1)
        XCTAssertEqual(room.uploads().count, 1)
        try room.publish(uploads: [])
        try await gone()
    }

    /// The end of the session has told already of what is lost.
    func testAFileThatIsTakenAfterTheEndOfTheSession() async throws {
        let (model, room) = try await open()
        try await choose("a", in: model.sheet)
        room.onFile { [gate] _ in await gate.pass() }
        tap(model.sheet)
        try await waitUntil("asked") { room.files.count == 1 }
        await account.signOut()
        gate.open()
        try await waitUntil("answered") { room.uploads().count == 1 || room.count("detach") == 1 }
        try await quietWindow(0.2)
        XCTAssertEqual(account.lostTexts(), [])
    }

    /// The main actor has not heard yet that the room asks something else: a yes to one question is none to another.
    func testAnotherQuestionThanTheOneOnTheButton() async throws {
        let (model, room) = try await open()
        try await choose("a", in: model.sheet)
        try await show(
            Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false), sending: .notEncrypted), in: room,
            model)
        try await rested(model.sheet)
        room.set(
            Records.changed(
                room.snapshot(),
                header: Records.header(send: .askUnencrypted(why: .noKey, keyLocked: false), sending: .notEncrypted)))
        tap(model.sheet)
        try await sent(model.sheet)
        XCTAssertFalse(room.calls.contains("agree"))
        XCTAssertEqual(room.files.count, 0)
        XCTAssertTrue(model.sheet.isOpen)
    }

    /// A picker that answers after its page.
    func testNobodyChoosesWithoutAPage() async throws {
        let sheet = try await open().model.sheet
        leave()
        XCTAssertEqual(sheet.expect(1, from: .files).count, 0)
        XCTAssertFalse(sheet.isOpen)
        XCTAssertNil(sheet.note)
    }

    /// The yes to the room's question had started it again just before.
    func testOneThatIsThrownAwayAsItBeginsAgain() async throws {
        let (model, room) = try await open()
        try await send("a", in: model)
        try await fails("upload-1", in: room, model)
        try room.upload("upload-1", .uploading, sent: 10)
        model.uploads.discard("upload-1")
        XCTAssertEqual(model.uploads.lines.first?.isBusy, true)
        try await waitUntil("no ring") { model.uploads.lines.first?.isBusy == false }
        XCTAssertEqual(model.uploads.lines.first?.shows, .progress)
        model.uploads.cancel("upload-1")
        try await gone()
    }

    /// The page is back while a call of the one before is under way: the core tells both handles.
    func testAFailureThatTwoHandlesHearOf() async throws {
        let (model, room) = try await open()
        try await send("a", "b", in: model)
        try await fails("upload-1", in: room, model)
        room.onUpload { [gate] _ in await gate.pass() }
        model.uploads.retry("upload-1")
        try await waitUntil("asked") { room.count("retryUpload upload-1") == 1 }
        leave()
        let (again, next) = try await open()
        try next.publish(uploads: room.uploads())
        try await waitUntil("there") { again.uploads.lines.count == 2 }
        try room.upload("upload-2", Self.network)
        try await quietWindow(0.1)
        try next.publish(uploads: room.uploads())
        try await waitUntil("said") { again.uploads.said?.what == .notSent }
        XCTAssertNil(app.messages.current)
        detached(room, 0)
        gate.open()
        try await waitUntil("answered") { room.count("detach") == 1 }
    }
}
