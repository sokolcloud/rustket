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

    private let failed = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))

    /// A message of "r1" that is on its way; its row.
    private func took(_ text: String) throws -> String {
        let number = try XCTUnwrap(store.took(Chat(rid: "r1"), Written(text), rest: .none))
        store.noted(number, "own-\(number)", isWatched: true)
        return "own-\(number)"
    }

    private func settle(_ id: String, _ delivery: Delivery) {
        store.saw(Chat(rid: "r1"), [Records.message(id, mine: true, delivery: delivery)])
    }

    private func list(
        _ rids: String..., filter: String = "", loaded: Bool = true, revision: UInt64 = 1
    ) -> RoomListSnapshot {
        let rooms = rids.map { Records.row($0) }
        return RoomListSnapshot(
            revision: revision, filter: filter, loaded: loaded,
            sections: [RoomSection(id: "x", kind: nil, title: .verbatim(text: "x"), rooms: rooms, folded: nil)])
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
        let number = try XCTUnwrap(store.took(Chat(rid: "r1"), "Walnuts", rest: ""))
        store.noted(number, "own", isWatched: true)
        await save()
        isTold(0, "it is on its way")
        let failed = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        store.saw(Chat(rid: "r1"), [Records.message("own", mine: true, delivery: failed)])
        isTold(0, "the disk is tried first")
        await store.idle()
        isTold(1, "also in an open room, whose field is empty")
    }

    /// The disk has it.
    func testWhatWasSavedBefore() async throws {
        type("Pecans", "r2")
        let number = try XCTUnwrap(store.took(Chat(rid: "r3"), "Hazelnuts", rest: ""))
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

    /// It refuses at once, not only after a while.
    func testARemovalWithADiskThatRefuses() async {
        type("Walnuts")
        files.refuse(true)
        await composers.hold()
        await store.idle()
        isTold(0)
        composers.signedOut()
        await store.idle()
        isTold(0)
    }

    /// The page belongs to the sign-in: whoever comes back is told.
    func testASessionThatHasEnded() async {
        open()
        type("Walnuts")
        files.refuse(true)
        composers.sessionEnded()
        await store.idle()
        isTold(0)
        composers.entered()
        composers.signedIn("alice")
        await store.idle()
        isTold(1)
        composers.sessionEnded()
        await store.idle()
        XCTAssertEqual(takenBack, 0, "it is at risk still")
        composers.entered()
        composers.signedIn("bob")
        await store.idle()
        XCTAssertEqual(takenBack, 1, "it is not bob's")
        type("Pecans", "r2")
        await save()
        isTold(1, "of bob's")
    }

    /// What was told of is at the server by now, and the rest is on the disk, which refuses still.
    func testAMessageThatWasSentMeanwhile() async throws {
        type("Pecans", "r2")
        await save()
        files.refuse(true)
        let message = try took("Walnuts")
        settle(message, failed)
        await store.idle()
        isTold(1)
        for _ in 0..<3 {
            settle(message, .sending)
            settle(message, failed)
            await store.idle()
        }
        isTold(0, "not with each try")
        XCTAssertEqual(takenBack, 0)
        settle(message, .sent)
        XCTAssertEqual(takenBack, 1)
        let next = try took("Almonds")
        settle(next, failed)
        await store.idle()
        isTold(1, "another one")
    }

    /// Nobody hears of its end any more: it may come back.
    func testAMessageThatWasLeft() async throws {
        files.refuse(true)
        _ = try took("Walnuts")
        await save()
        isTold(0)
        store.unwatched(Chat(rid: "r1"))
        await store.idle()
        isTold(1)
    }

    /// The file goes because another room is encrypted by now, and there is no new one.
    func testAMessageOfAFileThatHadToGo() async throws {
        settle(try took("Hazelnuts"), failed)
        type("Walnuts", "r2")
        await save()
        XCTAssertEqual(files.stored?.messages.count, 1)
        files.refuse(true, [.write])
        _ = store.saw("r2", Records.header(encrypted: true), isFresh: true)
        await store.idle()
        XCTAssertNil(files.stored)
        isTold(1)
    }

    /// Nor is a message of an encrypted room ever on the disk.
    func testAMessageOfAnEncryptedRoom() async throws {
        _ = store.saw("r1", Records.header(encrypted: true), isFresh: true)
        settle(try took("Walnuts"), failed)
        open("r2")
        files.refuse(true)
        type("Pecans", "r2")
        await save()
        XCTAssertTrue(store.isRefused)
        isTold(0)
    }

    /// Its field has said it once: that was another time.
    func testAFieldThatSaidItBefore() async {
        open()
        files.refuse(true)
        type("Walnuts")
        await save()
        files.refuse(false)
        await save()
        close()
        files.refuse(true)
        type("Pecans")
        await save()
        isTold(1)
    }

    /// The list knows the room no more. A search, whose list lacks most rooms, changes nothing of it.
    func testARoomThatIsGone() async {
        composers.take(list("r2"))
        files.refuse(true)
        type("Walnuts")
        await save()
        isTold(0)
        composers.take(list(filter: "x"))
        type("Pecans")
        await save()
        isTold(0, "while the person searches")
        XCTAssertEqual(composers.lostTexts(), [])
        open()
        composers.isOnTop = { _ in false }
        await save()
        isTold(1, "a link has opened it")
        close()
        composers.take(list("r1", filter: "x"))
        XCTAssertEqual(composers.lostTexts(), [.drafts], "it is there again")
    }

    /// Its text is at risk also while the list shows only what was searched for.
    func testARoomThatASearchDoesNotShow() async {
        composers.take(list("r1", "r2"))
        composers.take(list("r2", filter: "x"))
        files.refuse(true)
        type("Walnuts")
        await save()
        isTold(1)
        XCTAssertEqual(composers.lostTexts(), [.drafts])
    }

    /// Of the server's whole list nothing is known yet.
    func testAListThatIsNotWhole() async {
        composers.take(list("r2", loaded: false))
        composers.take(list(revision: 0))
        files.refuse(true)
        type("Walnuts")
        await save()
        isTold(1)
        XCTAssertEqual(composers.lostTexts(), [.drafts])
    }

    /// A link has opened a room that the list does not have, and a message of it did not go out.
    func testAMessageOfARoomThatIsNotInTheList() async throws {
        composers.take(list("r2"))
        open()
        settle(try took("Walnuts"), failed)
        XCTAssertEqual(composers.lostTexts(), [.messages])
        close()
        XCTAssertEqual(composers.lostTexts(), [], "nobody could read it")
    }

    /// Somebody else writes in a room of a link and leaves it, before their list is there.
    func testTheListOfSomebodyElse() async {
        for ends in [composers.sessionEnded, composers.signedOut] {
            composers.take(list("r1"))
            ends()
            await store.idle()
            composers.entered()
            composers.signedIn("bob")
            await store.idle()
            open("r9")
            type("Pecans", "r9")
            await save()
            close("r9")
            XCTAssertEqual(composers.lostTexts(), [.drafts])
            files.refuse(true)
            type("Pecans, almonds", "r9")
            await save()
            isTold(1)
            files.refuse(false)
            type("", "r9")
            await save()
        }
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
