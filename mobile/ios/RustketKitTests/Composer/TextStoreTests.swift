import RustketCore
import XCTest

@testable import RustketKit

/// What the store does with a text that is in the file already. No failure prints a text.
@MainActor
final class TextStoreTests: XCTestCase {
    private let files = MemoryFiles()
    private let clock = ManualClock()

    /// Of a process in which `user` is signed in.
    private func store(_ user: String = "alice") async -> TextStore {
        let store = TextStore(server: "a", files: files, clock: clock.model, log: { _ in })
        store.signedIn(user)
        await store.idle()
        return store
    }

    /// From now on nobody knows whether the room is encrypted.
    private func unsure(_ store: TextStore) {
        _ = store.saw("r1", Records.header(send: .encryptionRequired(block: .roomUnknown)), isFresh: true)
        XCTAssertEqual(store.secrecy("r1"), .unsure)
    }

    private func has(_ draft: String?, line: UInt = #line) {
        XCTAssertTrue(files.stored?.drafts[Chat(rid: "r1")]?.text == draft, "the draft in the file", line: line)
    }

    /// A write over the file that could not be deleted: what had to go is gone.
    func testNothingIsDeletedOnceTheFileWasWrittenOver() async {
        let store = await store()
        store.typed(Chat(rid: "r1"), "Walnuts")
        await store.save().value
        store.sessionEnded([:])
        files.refuse(true)
        store.signedIn("bob")
        await store.idle()
        has("Walnuts")
        files.refuse(false)
        store.typed(Chat(rid: "r1"), "Pecans")
        await store.save().value
        has("Pecans")
        let count = files.deletions
        store.readAgain()
        await store.idle()
        XCTAssertEqual(files.deletions, count)
        has("Pecans")
    }

    /// Also in a room of which nothing new is written.
    func testNothingFromBeforeASignOutComesIntoTheNextFile() async {
        for isOwn in [true, false] {
            let store = await store()
            store.typed(Chat(rid: "r1"), "Walnuts")
            await store.save().value
            has("Walnuts")
            unsure(store)
            if isOwn {
                store.signedOut()
                store.entered()
            } else {
                store.sessionEnded([:])
            }
            store.signedIn("bob")
            store.typed(Chat(rid: "r1"), "Pecans")
            await store.save().value
            await store.idle()
            has(nil)
        }
    }

    /// Without its id nobody could ask the server for it after a new start.
    func testAMessageThatStaysInTheFileGetsItsId() async throws {
        let store = await store()
        let number = try XCTUnwrap(store.took(Chat(rid: "r1"), "Walnuts", rest: ""))
        await store.save().value
        XCTAssertEqual(files.stored?.messages.map(\.id), [nil])
        unsure(store)
        store.noted(number, "m1", isWatched: true)
        await store.save().value
        XCTAssertEqual(files.stored?.messages.map(\.id), ["m1"])
    }

    /// The room becomes unsure before the empty field is written; what is typed then does not bring the old text back.
    func testADraftThatWasEmptiedIsNotKept() async {
        let store = await store()
        store.typed(Chat(rid: "r1"), "Walnuts")
        await store.save().value
        has("Walnuts")
        store.typed(Chat(rid: "r1"), "")
        unsure(store)
        store.typed(Chat(rid: "r1"), "Pecans")
        await store.save().value
        has(nil)
    }
}
