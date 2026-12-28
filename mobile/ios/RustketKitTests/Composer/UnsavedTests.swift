import RustketCore
import XCTest

@testable import RustketKit

/// What goes with the process because the disk refuses, and of which no field tells. No failure prints a text.
@MainActor
final class UnsavedTests: XCTestCase {
    private final class Deaf: RoomObserver {
        func onTimeline(timeline: TimelineSnapshot) throws {}
        func onClosed(reason: RoomClosedReason) throws {}
        func onUploads(uploads: [UploadRow]) throws {}
    }

    private let files = MemoryFiles()
    private let clock = ManualClock()
    private var store: TextStore!
    private var composers: Composers!
    private var told = 0
    private var takenBack = 0

    override func setUp() async throws {
        await start()
    }

    private func start() async {
        store = TextStore(server: "a", files: files, clock: clock.model, log: { _ in })
        composers = Composers(clock: clock.model, store: store, log: { _ in })
        composers.onUnsaved = { [unowned self] in if $0 { told += 1 } else { takenBack += 1 } }
        composers.signedIn("alice")
        await store.idle()
    }

    private func type(_ text: String, _ rid: String = "r1") {
        let composer = composers.of(rid)
        composer.typed(text, base: composer.version)
    }

    private func save() async {
        await store.save().value
        await store.idle()
    }

    private func open(_ rid: String = "r1") {
        composers.desk(rid).texts.open(FakeRoom(rid, observer: Deaf()), tracker: CallTracker()) { nil }
    }

    private func close(_ rid: String = "r1") { composers.desk(rid).texts.close() }

    private func isTold(_ times: Int, _ what: String = "", line: UInt = #line) {
        XCTAssertEqual(told, times, what, line: line)
        told = 0
    }

    /// Whoever leaves a room within the pause has not read its note.
    func testADraftOfARoomThatWasLeft() async {
        open()
        files.refuse(true)
        type("Walnuts")
        close()
        isTold(0)
        await save()
        isTold(1)
        // Once, whatever comes.
        type("Pecans", "r2")
        await save()
        isTold(0)
        // Until the disk has taken something.
        XCTAssertEqual(takenBack, 0)
        files.refuse(false)
        await save()
        isTold(0)
        XCTAssertEqual(takenBack, 1, "it is not so any more")
        files.refuse(true)
        type("Almonds", "r2")
        await save()
        isTold(1)
    }

    /// Its field has said it: neither while it is open nor when it is left.
    func testADraftWhoseFieldSaysIt() async {
        open()
        files.refuse(true)
        type("Walnuts")
        await save()
        XCTAssertNotNil(composers.of("r1").keptNote)
        close()
        await save()
        // Another room is opened and typed in.
        open("r2")
        type("Pecans", "r2")
        await save()
        close("r2")
        await save()
        isTold(0)
    }

    func testAMessageThatWaits() async throws {
        open()
        files.refuse(true)
        let number = try XCTUnwrap(store.took("r1", "Walnuts", rest: ""))
        store.noted(number, "own", isWatched: true)
        await save()
        isTold(0, "it is on its way")
        let failed = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        store.saw("r1", [Records.message("own", mine: true, delivery: failed)])
        isTold(0, "the disk is tried first")
        await store.idle()
        isTold(1, "also in an open room, whose field is empty")
    }

    /// The disk has it.
    func testWhatWasSavedBefore() async throws {
        type("Pecans", "r2")
        let number = try XCTUnwrap(store.took("r3", "Hazelnuts", rest: ""))
        store.noted(number, "own", isWatched: false)
        await save()
        open()
        files.refuse(true)
        type("Walnuts")
        await save()
        isTold(0)
        type("Pecans, almonds", "r2")
        await save()
        isTold(1)
    }

    /// The text of a room that is encrypted now had to leave the file, and the others with it.
    func testTheFileThatHadToGo() async {
        type("Walnuts")
        type("Pecans", "r2")
        await save()
        files.refuse(true, [.write])
        _ = store.saw("r1", Records.header(encrypted: true), isFresh: true)
        await store.idle()
        XCTAssertNil(files.stored)
        isTold(1)
    }

    /// Its text is never on the disk: that is no fault of the disk's.
    func testAnEncryptedRoom() async {
        _ = store.saw("r1", Records.header(encrypted: true), isFresh: true)
        open("r2")
        files.refuse(true)
        type("Walnuts")
        type("Pecans", "r2")
        await save()
        XCTAssertTrue(store.isRefused)
        isTold(0)
    }

    /// The store takes no text before it has read the file.
    func testAFileThatCannotBeRead() async {
        files.refuse(true, [.read])
        store = TextStore(server: "a", files: files, clock: clock.model, log: { _ in })
        composers = Composers(clock: clock.model, store: store, log: { _ in })
        composers.onUnsaved = { [unowned self] in if $0 { told += 1 } else { takenBack += 1 } }
        type("Walnuts")
        composers.signedIn("alice")
        await store.idle()
        isTold(1)
    }

    /// The question before leaving has named it.
    func testWhoeverLeavesIsNotToldAgain() async {
        type("Walnuts")
        files.refuse(true)
        let gate = files.hold(.before)
        let hold = Task { await composers.hold() }
        try? await waitUntil("waited for") { clock.waits.contains(TextStore.patience) && files.isReached }
        clock.advance(by: TextStore.patience)
        await hold.value
        gate.open()
        await store.idle()
        isTold(0, "a removal")
        composers.release()
        await store.idle()
        isTold(1, "it has failed")
        composers.signedOut()
        await store.idle()
        isTold(0, "a sign-out")
        XCTAssertEqual(takenBack, 1, "nothing is at risk any more")
        // Somebody else.
        composers.entered()
        composers.signedIn("bob")
        open()
        type("Pecans")
        await save()
        isTold(0, "the field says it")
        close()
        composers.isOnTop = { _ in false }
        type("Pecans", "r2")
        await save()
        isTold(1, "the one before was told, not this one")
    }

    func testNothingTypedIsNothingToTell() async {
        type("Walnuts")
        await save()
        files.refuse(true)
        type("")
        await save()
        isTold(0)
    }
}
