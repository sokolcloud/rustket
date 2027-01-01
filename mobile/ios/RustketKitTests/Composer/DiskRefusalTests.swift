import RustketCore
import XCTest

@testable import RustketKit

/// A disk that refuses: what the composers say, and what stays in the file. No failure prints a text.
@MainActor
final class DiskRefusalTests: XCTestCase {
    private let files = MemoryFiles()
    private let clock = ManualClock()
    private let log = FakeLog()
    private var store: TextStore!
    private var composers: Composers!

    /// Of a process in which `user` is signed in; nil: it is not known who.
    private func start(_ user: String? = "alice") async {
        store = TextStore(server: "a", files: files, clock: clock.model, log: { [log] in log.write($0) })
        composers = Composers(clock: clock.model, store: store, log: { [log] in log.write($0) })
        if let user { composers.signedIn(user) } else { composers.nobodyKnown() }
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

    private func comeToTheFront() async {
        composers.readAgain()
        await store.idle()
    }

    private func encrypt(_ rid: String = "r1") { _ = store.saw(rid, Records.header(encrypted: true), isFresh: true) }

    private func says(_ note: LocalizedText?, _ rid: String = "r1", line: UInt = #line) {
        XCTAssertEqual(composers.of(rid).keptNote, note, line: line)
    }

    private func has(_ text: String?, _ rid: String = "r1", line: UInt = #line) {
        XCTAssertTrue(files.stored?.drafts[Chat(rid: rid)]?.text == text, "the draft in the file", line: line)
    }

    private let kept = L10n.mobile_composer_kept_until_closed

    // What was typed in an encrypted room

    /// It comes back into the draft of a room that is plain by now. That takes no write, so the file goes.
    func testADraftThatASecretComesBackToLeavesTheDisk() async throws {
        await start()
        let chat = Chat(rid: "r1")
        encrypt()
        type("Walnuts")
        let number = try XCTUnwrap(store.took(chat, Written(text: "Walnuts", quotes: []), rest: .none))
        type("")
        _ = store.saw("r1", Records.header(), isFresh: true)
        type("Pecans")
        await save()
        has("Pecans")
        files.refuse(true, [.write])
        store.returned(number, chat, Written(text: "Walnuts\nPecans", quotes: []))
        await save()
        has(nil)
        XCTAssertNil(files.stored)
    }

    /// It was in memory only from its first letter on: the disk that refuses is not why.
    func testASecretIsNoTextThatTheDiskRefused() async {
        await start()
        encrypt()
        type("Walnuts")
        _ = store.saw("r1", Records.header(), isFresh: true)
        files.refuse(true, [.write])
        type("Pecans", "r2")
        await save()
        XCTAssertEqual(store.unsaved([:]).drafts, [Chat(rid: "r2")])
    }

    // The note

    func testItIsSaidFromTheFirstFailureUntilATrySucceeds() async throws {
        await start()
        type("Walnuts")
        await save()
        says(nil)
        files.refuse(true, [.write])
        type("Walnuts, pecans")
        says(nil)
        await save()
        says(kept)
        // A room that is opened now, from its first letter on.
        says(nil, "r2")
        type("Almonds", "r2")
        says(kept, "r2")
        type("", "r2")
        says(nil, "r2")
        // It stands while the next one is under way, and after that has failed.
        for text in ["one", "two"] {
            let gate = files.hold(.bytes)
            type(text)
            let task = store.save()
            try await waitUntil("at the disk") { files.isReached }
            says(kept)
            gate.open()
            await task.value
            says(kept)
        }
        XCTAssertEqual(log.taken().count, 1, "once, not with each try")
        has("Walnuts")
        // Without another letter.
        files.refuse(false)
        await comeToTheFront()
        says(nil)
        has("two")
        XCTAssertEqual(log.lines, [])
    }

    /// The text is from the file and stays there: not before it is another one.
    func testATextThatTheFileHas() async {
        await start()
        type("Pecans", "r2")
        await save()
        await start()
        files.refuse(true, [.write])
        type("Walnuts")
        await save()
        says(nil, "r2")
        type("Pecans, almonds", "r2")
        says(kept, "r2")
        XCTAssertTrue(composers.of("r2").isKeptNowhere)
        type("Pecans", "r2")
        says(nil, "r2")
        // By ear it was told already.
        XCTAssertTrue(composers.of("r2").isKeptNowhere)
    }

    /// Nothing changes after the room is opened.
    func testARoomOpenedLaterHasItAtOnce() async throws {
        try await fill()
        files.refuse(true, [.write])
        encrypt()
        await store.idle()
        XCTAssertNil(files.stored)
        says(kept, "r2")
    }

    /// The next letter writes too.
    func testTheNextChangeTriesAgain() async throws {
        await start()
        files.refuse(true, [.write])
        type("Walnuts")
        await save()
        says(kept)
        files.refuse(false)
        type("Walnuts, pecans")
        clock.advance(by: TextStore.pause)
        try await waitUntil("written") { composers.of("r1").keptNote == nil }
        has("Walnuts, pecans")
    }

    func testAFileThatCannotBeLookedForOrRead() async {
        await start()
        type("Walnuts")
        await save()
        files.refuse(true, [.look, .read])
        await start(nil)
        type("Pecans")
        says(kept)
        composers.signedIn("alice")
        await store.idle()
        says(kept)
        await comeToTheFront()
        says(kept)
        files.refuse(false)
        await comeToTheFront()
        says(nil)
        XCTAssertTrue(composers.of("r1").text == "Walnuts\nPecans")
        has("Walnuts\nPecans")
    }

    /// Whoever is signed in is known at once: nobody has to look for the file first.
    func testAFileThatCannotBeRead() async {
        await start()
        type("Walnuts")
        await save()
        files.refuse(true, [.read])
        await start()
        type("Pecans")
        says(kept)
        files.refuse(false)
        await comeToTheFront()
        says(nil)
        has("Walnuts\nPecans")
    }

    /// The write that would end it never comes: the file has the text of whoever comes back.
    func testWhatIsInTheFileAgainNeedsNoWrite() async throws {
        for failsLate in [false, true] {
            await start()
            type("Walnuts")
            await save()
            files.refuse(true, [.write])
            type("Pecans", "r2")
            if !failsLate { await save() }
            let gate = failsLate ? files.hold(.bytes) : nil
            let task = store.save()
            if failsLate { try await waitUntil("at the disk") { files.isReached } }
            type("", "r2")
            composers.sessionEnded()
            composers.entered()
            composers.signedIn("alice")
            gate?.open()
            await task.value
            await store.idle()
            files.refuse(false)
            has("Walnuts")
            says(nil)
        }
    }

    func testAFailedDeletionIsNoReason() async {
        await start()
        type("Walnuts")
        await save()
        files.refuse(true)
        // There is nothing to keep: the file is to go.
        type("")
        await save()
        has("Walnuts")
        type("Pecans")
        says(nil)
        files.refuse(true, [.delete])
        composers.signedOut()
        await store.idle()
        XCTAssertNotNil(files.stored)
        composers.entered()
        composers.signedIn("bob")
        type("Almonds")
        says(nil)
        await save()
        says(nil)
        has("Almonds")
    }

    func testAnEncryptedRoomKeepsItsOwnSentence() async {
        await start()
        files.refuse(true)
        type("Walnuts")
        type("Pecans", "r2")
        await save()
        says(kept)
        encrypt()
        says(L10n.mobile_composer_kept_memory)
        says(kept, "r2")
        await store.idle()
        files.refuse(false)
        await comeToTheFront()
        says(L10n.mobile_composer_kept_memory)
        says(nil, "r2")
    }

    /// Without a file nothing was ever promised.
    func testWithoutAFileNothingIsSaid() async {
        store = TextStore(clock: clock.model, log: { _ in })
        composers = Composers(clock: clock.model, store: store, log: { _ in })
        composers.signedIn("alice")
        type("Walnuts")
        await save()
        await comeToTheFront()
        says(nil)
    }

    // A text that has to leave the file

    /// A draft and a message of "r1", and a draft of "r2", are on the disk.
    private func fill() async throws {
        await start()
        _ = try XCTUnwrap(store.took(Chat(rid: "r1"), "Hazelnuts", rest: ""))
        type("Walnuts")
        type("Pecans", "r2")
        await save()
        XCTAssertEqual(files.stored?.messages.count, 1)
    }

    private func hasNothingOfTheRoom(line: UInt = #line) {
        has(nil, line: line)
        XCTAssertEqual(files.stored?.messages.count ?? 0, 0, line: line)
    }

    /// The disk is full until the old file has gone.
    func testTheDeletionMakesRoomForTheRest() async throws {
        try await fill()
        files.fill(true)
        encrypt()
        await store.idle()
        hasNothingOfTheRoom()
        has("Pecans", "r2")
        says(nil, "r2")
        XCTAssertEqual(files.deletions, 1)
        let writes = files.writes
        await comeToTheFront()
        XCTAssertEqual(files.writes, writes)
    }

    /// Only a message of the room lies there.
    func testAMessageAloneHasToGoToo() async throws {
        await start()
        _ = try XCTUnwrap(store.took(Chat(rid: "r1"), "Hazelnuts", rest: ""))
        type("Pecans", "r2")
        await save()
        files.fill(true)
        encrypt()
        await store.idle()
        hasNothingOfTheRoom()
        has("Pecans", "r2")
    }

    /// Nothing of any room that is not encrypted is a reason to delete what lies there.
    func testAFullDiskAloneDeletesNothing() async throws {
        try await fill()
        files.fill(true)
        type("Walnuts, almonds")
        await save()
        has("Walnuts")
        XCTAssertEqual(files.deletions, 0)
        says(kept)
    }

    func testTheRestStaysInMemoryUntilItIsWritten() async throws {
        try await fill()
        files.refuse(true, [.write])
        encrypt()
        await store.idle()
        XCTAssertNil(files.stored)
        XCTAssertTrue(store.draft(Chat(rid: "r1"))?.text == "Walnuts" && store.draft(Chat(rid: "r2"))?.text == "Pecans")
        says(L10n.mobile_composer_kept_memory)
        says(kept, "r2")
        XCTAssertEqual(log.taken().count, 1)
        files.refuse(false)
        await comeToTheFront()
        hasNothingOfTheRoom()
        has("Pecans", "r2")
        says(nil, "r2")
    }

    func testADeletionThatFailsIsMadeUpFor() async throws {
        try await fill()
        files.refuse(true)
        encrypt()
        await store.idle()
        has("Walnuts")
        // It lies there still.
        says(nil, "r2")
        // It fills up only while the old file is there.
        files.refuse(false)
        files.fill(true)
        await comeToTheFront()
        hasNothingOfTheRoom()
        has("Pecans", "r2")
        says(nil, "r2")
    }

    /// While the old file goes, before the bytes of the rest are there, and when they are.
    func testASignOutInTheMiddleLeavesNoFile() async throws {
        for place in [MemoryFiles.Place.deletion, .bytes, .after] {
            for next in [nil, "bob"] {
                try await fill()
                files.fill(true)
                let deletion = files.hold(.deletion)
                encrypt()
                try await waitUntil("at the deletion") { files.isReached }
                var gate = deletion
                if place != .deletion {
                    gate = files.hold(place)
                    deletion.open()
                    try await waitUntil("at the second write") { files.isReached }
                }
                composers.signedOut()
                if let next {
                    composers.entered()
                    composers.signedIn(next)
                    type("Almonds", "r2")
                }
                gate.open()
                await save()
                has(next.map { _ in "Almonds" }, "r2")
                XCTAssertTrue(files.stored?.user == next, "\(place)")
                hasNothingOfTheRoom()
                files.fill(false)
                files.refuse(false)
                composers.signedOut()
                await store.idle()
            }
        }
    }

    /// The same person is back while the old file goes, and the room is not encrypted any more: the file that has gone
    /// does not count as written. What was typed there stays off the disk.
    func testTheSamePersonComesBackInTheMiddle() async throws {
        try await fill()
        files.refuse(true, [.write])
        let gate = files.hold(.deletion)
        encrypt()
        try await waitUntil("at the deletion") { files.isReached }
        _ = store.saw("r1", Records.header(), isFresh: true)
        composers.sessionEnded()
        composers.signedIn("alice")
        gate.open()
        await store.idle()
        XCTAssertNil(files.stored)
        files.refuse(false)
        await comeToTheFront()
        hasNothingOfTheRoom()
        XCTAssertTrue(composers.of("r1").text == "Walnuts")
        has("Pecans", "r2")
    }

    /// Somebody else signs in while the old file goes.
    func testAnotherPersonInTheMiddle() async throws {
        try await fill()
        files.fill(true)
        let gate = files.hold(.deletion)
        encrypt()
        try await waitUntil("at the deletion") { files.isReached }
        composers.sessionEnded()
        composers.signedIn("bob")
        type("Almonds", "r2")
        gate.open()
        await save()
        XCTAssertTrue(files.stored?.user == "bob")
        has("Almonds", "r2")
        hasNothingOfTheRoom()
    }

    /// A removal that fails leaves everything as it was, and what had to go goes then.
    func testAWriteThatFailsDuringARemovalDeletesNothing() async throws {
        try await fill()
        files.fill(true)
        let gate = files.hold(.bytes)
        encrypt()
        let hold = Task { await composers.hold() }
        try await waitUntil("waited for") { clock.waits.contains(TextStore.patience) && files.isReached }
        clock.advance(by: TextStore.patience)
        await hold.value
        gate.open()
        await store.idle()
        has("Pecans", "r2")
        XCTAssertEqual(files.deletions, 0)
        composers.release()
        await store.idle()
        hasNothingOfTheRoom()
        has("Pecans", "r2")
    }

    /// The disk answers a write only when the workspace is being removed, which then fails.
    func testAWriteThatEndsDuringARemoval() async throws {
        await start()
        type("Walnuts")
        type("Pecans", "r2")
        let gate = files.hold(.after)
        let hold = Task { await composers.hold() }
        try await waitUntil("waited for") { clock.waits.contains(TextStore.patience) && files.isReached }
        clock.advance(by: TextStore.patience)
        await hold.value
        gate.open()
        await store.idle()
        files.fill(true)
        composers.release()
        encrypt()
        await store.idle()
        hasNothingOfTheRoom()
        has("Pecans", "r2")
    }
}
