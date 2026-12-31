import RustketCore
import XCTest

@testable import RustketKit

/// A room and its threads have texts of their own, in memory and in the file. No failure prints a text.
@MainActor
final class ChatTextsTests: XCTestCase {
    private let files = MemoryFiles()
    private let clock = ManualClock()
    private let room = Chat(rid: "r1")
    private let thread = Chat(rid: "r1", thread: "t")
    private let next = Chat(rid: "r1", thread: "u")

    private func edit(_ message: String, _ text: String) -> KeptTexts.Edit {
        KeptTexts.Edit(message: message, base: "a", text: text, at: 5)
    }

    private func store() async -> TextStore {
        let store = TextStore(server: "a", files: files, clock: clock.model, log: { _ in })
        store.signedIn("alice")
        await store.idle()
        return store
    }

    private func save(_ store: TextStore) async {
        await store.save().value
        await store.idle()
    }

    // The file

    /// The bytes with their members in one order: without it no two writes are the same.
    private func sorted(_ data: Data) throws -> Data {
        try JSONSerialization.data(withJSONObject: JSONSerialization.jsonObject(with: data), options: .sortedKeys)
    }

    func testAFileOfBeforeIsWrittenAsItWas() async throws {
        let file = Data(
            """
            {"v":1,"user":"alice","drafts":{"r1":{"text":"Walnuts","at":5,"quotes":[{"id":"a","at":7}]}},
            "unsent":[{"rid":"r1","id":"m1","text":"Pecans","at":6}],
            "edits":[{"rid":"r1","id":"m","base":"a","text":"b","at":5}]}
            """.utf8)
        let texts = try KeptTexts(decoding: file)
        XCTAssertTrue(Array(texts.drafts.keys) == [room] && Array(texts.edits.keys) == [room])
        XCTAssertTrue(texts.messages.map(\.chat) == [room])
        XCTAssertTrue(try sorted(XCTUnwrap(texts.encoded())) == sorted(file))
    }

    func testTheFileKeepsTheTextsOfEachThread() async throws {
        let quotes = [KeptTexts.Quote(id: "a", at: 7)]
        let texts = KeptTexts(
            user: "alice",
            drafts: [
                room: .init(text: "Walnuts", quotes: [], at: 1), thread: .init(text: "Pecans", quotes: quotes, at: 2),
                next: .init(text: "Almonds", quotes: [], at: 3),
            ],
            messages: [room, thread, next].map { .init(chat: $0, id: "m", text: "x", quotes: [], at: 4) },
            edits: [room: [edit("m", "b")], thread: [edit("m", "c"), edit("n", "d")]])
        let bytes = try XCTUnwrap(texts.encoded())
        XCTAssertTrue(try KeptTexts(decoding: bytes) == texts)
        // An app of before takes no thread's draft for the room's.
        let members = try XCTUnwrap(try JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        let drafts = try XCTUnwrap(members["drafts"] as? [String: [String: Any]])
        XCTAssertTrue(drafts.count == 1 && drafts["r1"]?["text"] as? String == "Walnuts")
        // There is a file for one alone.
        let alone = KeptTexts(user: "alice", drafts: [thread: .init(text: "Pecans", quotes: [], at: 2)])
        XCTAssertTrue(try KeptTexts(decoding: XCTUnwrap(alone.encoded())) == alone)
    }

    func testADamagedDraftOfAThreadIsLeftOut() async throws {
        let good = #"{"rid":"r1","thread":"t","text":"b","at":5}"#
        let table = [
            (#"[\#(good),{"rid":"r1","text":"b","at":5},5,null,{"rid":"r1","thread":"u","at":5}]"#, [thread]),
            ("5", []), (good, []), ("null", []), ("[]", []),
        ]
        for (number, (drafts, read)) in table.enumerated() {
            let file = """
                {"v":1,"user":"alice","drafts":{"r1":{"text":"Walnuts","at":5}},"unsent":[],"threadDrafts":\(drafts)}
                """
            let texts = try KeptTexts(decoding: Data(file.utf8))
            XCTAssertTrue(texts.drafts[room]?.text == "Walnuts", "number \(number)")
            XCTAssertTrue(Set(texts.drafts.keys) == Set(read + [room]), "number \(number)")
        }
    }

    // The store

    func testEachHasItsOwnTextsAndTheirEnds() async throws {
        let store = await store()
        store.typed(room, "Walnuts")
        store.typed(thread, "Pecans")
        store.edited(thread, [edit("m", "b")])
        let sent = try XCTUnwrap(store.took(thread, "Pecans", rest: ""))
        XCTAssertTrue(store.draft(room)?.text == "Walnuts")
        XCTAssertNil(store.draft(thread))
        XCTAssertTrue(store.edits(room).isEmpty && store.edits(thread).count == 1)
        store.noted(sent, "own", isWatched: false)
        XCTAssertTrue(store.left(room).isEmpty)
        XCTAssertEqual(store.left(thread).map(\.number), [sent])
        XCTAssertNil(store.number(room, id: "own"))
        await save(store)

        let again = await self.store()
        XCTAssertTrue(again.draft(room)?.text == "Walnuts" && again.left(room).isEmpty)
        XCTAssertTrue(again.left(thread).map(\.text) == ["Pecans"] && again.edits(thread).map(\.text) == ["b"])
        again.returned(try XCTUnwrap(again.left(thread).first).number, thread, "Pecans")
        XCTAssertTrue(again.draft(room)?.text == "Walnuts" && again.draft(thread)?.text == "Pecans")
    }

    func testARoomThatIsEncryptedTakesItsThreadsFromTheDisk() async throws {
        let store = await store()
        let other = Chat(rid: "r2", thread: "t")
        for chat in [room, thread, other] {
            store.typed(chat, "Walnuts")
            store.edited(chat, [edit("m", "b")])
            _ = try XCTUnwrap(store.took(chat, "Pecans", rest: "Walnuts"))
        }
        await save(store)
        XCTAssertEqual(files.stored?.drafts.count, 3)
        store.saw("r1", rowIsEncrypted: true)
        await save(store)
        let file = try XCTUnwrap(files.stored)
        XCTAssertTrue(Array(file.drafts.keys) == [other] && Array(file.edits.keys) == [other])
        XCTAssertTrue(file.messages.map(\.chat) == [other])
        XCTAssertTrue(store.draft(thread)?.text == "Walnuts", "in memory it stays")
    }

    /// Encrypted, not any more, and then nobody knows, before one write has begun: what the file had must still go.
    func testWhatAnEncryptedRoomHadOnTheDiskDoesNotStayThereOnceNobodyKnows() async throws {
        for chat in [room, thread] {
            let store = await store()
            store.typed(chat, "Walnuts")
            store.edited(chat, [edit("m", "b")])
            _ = try XCTUnwrap(store.took(chat, "Pecans", rest: "Walnuts"))
            await save(store)
            XCTAssertEqual(files.stored?.messages.count, 1)
            _ = store.saw("r1", Records.header(encrypted: true), isFresh: true)
            _ = store.saw("r1", Records.header(), isFresh: true)
            _ = store.saw("r1", Records.header(send: .encryptionRequired(block: .roomUnknown)), isFresh: true)
            XCTAssertEqual(store.secrecy("r1"), .unsure)
            await save(store)
            XCTAssertNil(files.stored)
        }
    }

    func testTheRoomIsMarkedWhileEitherHasAText() async {
        let store = await store()
        store.typed(room, "Walnuts")
        store.typed(thread, "Pecans")
        XCTAssertEqual(store.rooms, ["r1"])
        store.typed(room, "")
        XCTAssertEqual(store.rooms, ["r1"])
        store.edited(next, [edit("m", "b")])
        store.typed(thread, "")
        XCTAssertEqual(store.rooms, ["r1"])
        store.edited(next, [])
        XCTAssertEqual(store.rooms, [])
    }

    /// Whoever tells that the room is gone has told of all that was unsent there.
    func testTheEndOfTheRoomIsThatOfItsThreads() async throws {
        let store = await store()
        let number = try XCTUnwrap(store.took(thread, "Pecans", rest: ""))
        store.noted(number, "own", isWatched: true)
        XCTAssertTrue(store.losesMessage("r1", hasEnded: true))
        XCTAssertFalse(store.losesMessage("r2", hasEnded: true))
        store.saidLost("r1")
        XCTAssertFalse(store.losesMessage("r1", hasEnded: true))
    }

    /// Its first message is asked for while something waits there. Once it is known to be gone what is left names the
    /// thread only until the core has answered.
    func testAThreadThatIsGoneIsNotLookedForAgain() async throws {
        let store = TextStore(asksCore: true, clock: clock.model, log: { _ in })
        store.signedIn("alice")
        store.coreHas([], of: [])
        store.typed(room, "Walnuts")
        XCTAssertEqual(store.threadsWithTexts("r1"), [])
        let number = try XCTUnwrap(store.took(thread, "Pecans", rest: ""))
        store.noted(number, "own", isWatched: true)
        XCTAssertEqual(store.threadsWithTexts("r1"), [], "it is on its way")
        store.noted(number, "own", isWatched: false)
        store.edited(next, [edit("m", "b")])
        XCTAssertEqual(store.threadsWithTexts("r1"), ["t", "u"])
        XCTAssertEqual(store.threadsWithTexts("r2"), [])
        store.threadIsGone(thread)
        XCTAssertTrue(store.chats.contains(thread))
        XCTAssertEqual(store.threadsWithTexts("r1"), ["u"])
    }

    /// What waits in a thread is its newest message that was not sent, also when the core keeps it and nobody hears of
    /// its row. One that the core is sending is none, nor does a line say "Draft" of it.
    func testTheNewestMessageOfAThreadThatWasNotSentWaits() async throws {
        let store = TextStore(asksCore: true, clock: clock.model, log: { _ in })
        store.signedIn("alice")
        store.coreHas([], of: [])
        func core(_ failed: Bool...) {
            let all = failed.enumerated().map { index, isFailed in
                CoreMessage(chat: thread, id: "own\(index)", isOnDisk: true, isFailed: isFailed)
            }
            store.coreHas(all, of: store.numbered)
        }
        for (index, text) in ["Pecans", "Walnuts"].enumerated() {
            let number = try XCTUnwrap(store.took(thread, text, rest: ""))
            store.noted(number, "own\(index)", isWatched: true)
        }
        let rows = (0..<2).map {
            Records.message("own\($0)", mine: true, delivery: .failed(error: ErrorInfo(kind: .server, reason: nil)))
        }
        store.saw(thread, rows)
        XCTAssertTrue(store.waiting("r1") == [WaitingText(thread: "t", text: "Walnuts", isFailed: true)])
        core(true, true)
        store.unwatched(thread)
        XCTAssertTrue(store.waiting("r1") == [WaitingText(thread: "t", text: "Walnuts", isFailed: true)])
        XCTAssertEqual(store.threads, [thread])
        XCTAssertEqual(store.chats, [], "the core marks the room")
        core(true, false)
        XCTAssertTrue(store.waiting("r1") == [WaitingText(thread: "t", text: "Pecans", isFailed: true)])
        core(false, false)
        XCTAssertTrue(store.waiting("r1").isEmpty)
        XCTAssertEqual(store.threads, [])
        // One that only the core has marks the button.
        store.coreHas([CoreMessage(chat: next, id: "far", isOnDisk: true, isFailed: true)], of: store.numbered)
        XCTAssertEqual(store.threads, [next])
        XCTAssertTrue(store.waiting("r1").isEmpty)
    }

    /// The core throws its copies away with the answer: not before ours is in the file, as long as that can be.
    func testTheCoreIsNotAskedForTheOnlyCopyThatLasts() async throws {
        for (header, isAsked) in [
            (Records.header(), true), (Records.header(encrypted: true), true),
            (Records.header(send: .encryptionRequired(block: .roomUnknown)), false),
        ] {
            let store = TextStore(server: "a", files: files, asksCore: true, clock: clock.model, log: { _ in })
            store.signedIn("alice")
            await store.idle()
            _ = store.saw("r1", header, isFresh: true)
            func core(isOnDisk: Bool) {
                store.coreHas(
                    [CoreMessage(chat: thread, id: "own", isOnDisk: isOnDisk, isFailed: true)], of: store.numbered)
            }
            let number = try XCTUnwrap(store.took(thread, "Pecans", rest: ""))
            store.noted(number, "own", isWatched: false)
            core(isOnDisk: true)
            await save(store)
            XCTAssertEqual(store.recovers(thread) != nil, isAsked)
            core(isOnDisk: false)
            XCTAssertNotNil(store.recovers(thread), "the core has it in memory only")
        }
    }

    // The composers

    func testEachHasAComposerAndALineOfItsOwn() async {
        let store = await store()
        let composers = Composers(clock: clock.model, store: store, log: { _ in })
        var marks: [Set<String>] = []
        composers.onMarks = { marks.append($0) }
        let (one, other) = (composers.desk(room), composers.desk(thread))
        XCTAssertFalse(one.composer === other.composer || one.line === other.line || one.edit === other.edit)
        XCTAssertTrue(composers.desk(thread).composer === other.composer)
        one.composer.typed("Walnuts", base: one.composer.version)
        other.composer.typed("Pecans", base: other.composer.version)
        XCTAssertTrue(one.composer.text == "Walnuts" && other.composer.text == "Pecans")
        one.composer.typed("", base: one.composer.version)
        XCTAssertEqual(marks, [["r1"]])
        other.composer.typed("", base: other.composer.version)
        XCTAssertEqual(marks, [["r1"], []])
        store.saw("r1", rowIsEncrypted: true)
        XCTAssertTrue(one.composer.isInMemoryOnly && other.composer.isInMemoryOnly)
    }

    /// Of a chat the type alone.
    func testAChatIsNotPrinted() async {
        var printed = "\(thread)" + String(reflecting: thread)
        dump(thread, to: &printed)
        dump(HomePlace.chat(thread), to: &printed)
        XCTAssertFalse(printed.contains("r1") || printed.contains("\"t\""))
    }
}
