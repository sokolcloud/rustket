import RustketCore
import XCTest

@testable import RustketKit

/// The quotes of what was typed outlive the process, in a whole app over a real folder. Of the quoted messages only id
/// and time are ever on the disk.
@MainActor
final class KeptQuotesTests: KeptTextsTestCase {
    private func quote(_ id: String, _ at: Int64? = 7) -> Quote {
        Quote(id: id, atMs: at, words: QuoteWords(author: "Hazel", excerpt: "Pistachios"))
    }

    private func ids(_ composer: ComposerModel) -> [String] { composer.quotes.map(\.id) }

    /// As the app before this one reads its file.
    private struct Before: Decodable {
        struct Draft: Decodable {
            let text: String
            let at: Int64
        }
        struct Message: Decodable {
            let rid: String
            let id: String?
            let text: String
            let at: Int64
        }
        let v: Int
        let user: String
        let drafts: [String: Draft]
        let unsent: [Message]
    }

    // The file

    func testAFileWithoutQuotesIsRead() async throws {
        let file = """
            {"v":1,"user":"alice","drafts":{"r1":{"text":"Walnuts","at":5}},
            "unsent":[{"rid":"r1","id":"m1","text":"Pecans","at":6}]}
            """
        let texts = try KeptTexts(decoding: Data(file.utf8))
        XCTAssertTrue(texts.drafts["r1"] == .init(text: "Walnuts", quotes: [], at: 5))
        XCTAssertTrue(texts.messages == [.init(rid: "r1", id: "m1", text: "Pecans", quotes: [], at: 6)])
    }

    func testTheAppBeforeReadsTheFileWithoutItsQuotes() async throws {
        let quotes = [KeptTexts.Quote(id: "a", at: 7), KeptTexts.Quote(id: "b", at: nil)]
        let texts = KeptTexts(
            user: "alice", drafts: ["r1": .init(text: "Walnuts", quotes: quotes, at: 5)],
            messages: [.init(rid: "r1", id: "m1", text: "Pecans", quotes: quotes, at: 6)])
        let bytes = try XCTUnwrap(try texts.encoded())
        let before = try JSONDecoder().decode(Before.self, from: bytes)
        XCTAssertEqual(before.v, 1)
        XCTAssertTrue(before.drafts["r1"]?.text == "Walnuts")
        XCTAssertTrue(before.unsent.map(\.text) == ["Pecans"])
        XCTAssertTrue(try KeptTexts(decoding: bytes) == texts)
        // One without quotes looks as it always did.
        let plain = try KeptTexts(user: "alice", drafts: ["r1": .init(text: "Walnuts", at: 5)]).encoded()
        XCTAssertFalse(String(decoding: plain ?? Data(), as: UTF8.self).contains("quotes"))
    }

    /// The text stays, whatever has become of its quotes.
    func testADamagedQuoteIsLeftOut() async throws {
        let long = String(repeating: "x", count: 256)
        let table: [(String, [KeptTexts.Quote])] = [
            (
                #"[{"id":"a","at":7},{"at":7},5,null,{"id":"b"},{"id":"c","at":"x"},{"id":""}]"#,
                [.init(id: "a", at: 7), .init(id: "b", at: nil)]
            ),
            (
                #"[{"id":"\#(long)","at":7},{"id":"\#(long.dropLast())","at":7}]"#,
                [.init(id: String(long.dropLast()), at: 7)]
            ),
            ("5", []), (#"{"id":"a"}"#, []), ("null", []), ("[]", []),
        ]
        for (number, (quotes, read)) in table.enumerated() {
            let file = """
                {"v":1,"user":"alice","drafts":{"r1":{"text":"Walnuts","quotes":\(quotes),"at":5}},
                "unsent":[{"rid":"r1","text":"Pecans","quotes":\(quotes),"at":6}]}
                """
            let texts = try KeptTexts(decoding: Data(file.utf8))
            XCTAssertTrue(texts.drafts["r1"] == .init(text: "Walnuts", quotes: read, at: 5), "number \(number)")
            XCTAssertTrue(texts.messages.first?.quotes == read, "number \(number)")
            XCTAssertTrue(texts.messages.first?.text == "Pecans", "number \(number)")
        }
    }

    // Over new starts

    func testAQuoteThatIsChosenAfterTheTextWasWrittenIsWrittenToo() async throws {
        let composer = try await open().model.writing.composer
        type("Walnuts", composer)
        try await pause()
        _ = composer.choose(quote("quoted1"))
        try await pause()
        has("quoted1")
        for word in ["Hazel", "Pistachios"] { has(word, false) }
        try await restart()
        try await waitUntil("marked") { isMarked() }
        let (model, room) = try await open()
        let after = model.writing.composer
        XCTAssertTrue(after.text == "Walnuts")
        XCTAssertTrue(after.quotes == [Quote(id: "quoted1", atMs: 7, words: nil)])
        XCTAssertTrue(room.drafts == ["Walnuts"], "the core knows of no quotes")
        after.removeQuote("quoted1")
        try await pause()
        has("quoted1", false)
        has("Walnuts")
    }

    /// Two messages from before can bring more than one can have.
    func testMoreThanTwentySurviveTwoStarts() async throws {
        let quotes = (0..<25).map { KeptTexts.Quote(id: "quoted\($0)", at: Int64($0)) }
        let texts = KeptTexts(user: "alice", drafts: ["general": .init(text: "Walnuts", quotes: quotes, at: 1)])
        try await restart { try texts.encoded()!.write(to: files!.file("a.json")) }
        for text in ["Walnuts!", "Walnuts!!"] {
            try await waitUntil("read") { isMarked() }
            let composer = try await open().model.writing.composer
            XCTAssertEqual(ids(composer), quotes.map(\.id))
            XCTAssertEqual(composer.choose(quote("one more")), .full)
            type(text, composer)
            try await pause()
            try await restart()
        }
    }

    /// The file is read only after something was typed and chosen: nothing of either is lost.
    func testAFileThatIsReadLate() async throws {
        let texts = KeptTexts(
            user: "alice", drafts: ["general": .init(text: "Walnuts", quotes: [.init(id: "old", at: 1)], at: 1)])
        try await end()
        try texts.encoded()!.write(to: files!.file("a.json"))
        let gate = files!.hold(.read)
        try await start()
        let composer = try await open().model.writing.composer
        for id in ["new", "old"] { _ = composer.choose(quote(id)) }
        type("Pecans", composer)
        gate.open()
        try await waitUntil("joined") { composer.text == "Walnuts\nPecans" }
        XCTAssertEqual(ids(composer), ["old", "new"])
        try await pause()
        has("old")
        has("new")
    }

    /// The server ends the session twice before the disk has answered.
    func testSessionsThatEndBeforeTheFileIsRead() async throws {
        let texts = KeptTexts(
            user: "alice", drafts: ["r1": .init(text: "Walnuts", quotes: [.init(id: "old", at: 1)], at: 1)])
        try texts.encoded()!.write(to: disk.file("b.json"))
        let gate = disk.hold(.read)
        let store = TextStore(server: "b", files: disk, clock: clock.model, log: { _ in })
        store.signedIn("alice")
        store.sessionEnded(["r1": Written(text: "Pecans", quotes: [quote("new"), quote("old")])])
        store.signedIn("alice")
        store.sessionEnded(["r1": Written(text: "Almonds", quotes: [quote("last")])])
        gate.open()
        await store.idle()
        store.signedIn("alice")
        await store.idle()
        let draft = store.draft("r1")
        XCTAssertTrue(draft?.text == "Walnuts\nPecans\nAlmonds")
        XCTAssertEqual(draft?.quotes.map(\.id), ["old", "new", "last"])
    }

    /// Between the tap and the server's word the message has its quotes, and the draft has none.
    func testAMessageThatWasCutComesBackWithItsQuotes() async throws {
        let (model, room) = try await open()
        try room.publish(Records.timeline([Records.message("quoted1", body: RowRecords.plain("x"))], version: 50))
        try await waitUntil("a row") { model.newest?.rows.count == 1 }
        let gate = hold(room)
        let composer = model.writing.composer
        _ = composer.choose(quote("quoted1"))
        tap("Walnuts", composer)
        try await waitUntil("called") { room.count("send") == 1 }
        try await pause()
        let kept = try KeptTexts(decoding: Data(contentsOf: disk.file("a.json")))
        XCTAssertTrue(kept.messages.map { $0.quotes.map(\.id) } == [["quoted1"]])
        XCTAssertTrue(kept.drafts.isEmpty)
        disk.die()
        gate.open()
        try await restart()
        let after = try await open().model.writing.composer
        try await waitUntil("back") { after.text == "Walnuts" }
        XCTAssertEqual(ids(after), ["quoted1"])
        XCTAssertEqual(after.note, L10n.mobile_composer_came_back_unsure)
    }

    /// It has a row and an id, and the core has lost it with the process: nobody has it but the file.
    func testAMessageThatWaitedForTheConnectionComesBackWithItsQuotes() async throws {
        let quoted = Records.message("quoted1", body: RowRecords.plain("x"))
        let (model, room) = try await open(quoted)
        _ = model.writing.composer.choose(quote("quoted1"))
        tap("Walnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().rows.count == 2 }
        try room.settle("own-1", .waiting(reason: .connection))
        try await waitUntil("noted") { disk.holds("own-1") }
        XCTAssertTrue(model.writing.composer.text == "")
        XCTAssertEqual(ids(model.writing.composer), [])
        try await restart()
        app.open(.room(rid: "general"))
        let next = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { next.phase == .open && a.opened.count == 1 }
        let after = a.opened[0]
        after.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        try after.publish(Records.timeline([quoted], version: 200))
        let composer = next.writing.composer
        try await waitUntil("back") { composer.text == "Walnuts" }
        XCTAssertEqual(ids(composer), ["quoted1"])
        XCTAssertEqual(composer.error, L10n.mobile_composer_came_back)
        try await written()
        try await quietWindow(0.1)
        XCTAssertTrue(composer.text == "Walnuts", "twice")
        XCTAssertEqual(ids(composer), ["quoted1"])
        XCTAssertEqual(after.count("send"), 0, "it goes out by itself")
        composer.send(composer.text, base: composer.version)
        try await waitUntil("sent") { after.snapshot().rows.count == 2 }
        XCTAssertTrue(after.texts == ["Walnuts"])
        XCTAssertEqual(after.quotes, [["quoted1"]])
        try after.settle("own-1")
        try await waitUntil("settled") { disk.names.isEmpty }
        XCTAssertTrue(composer.text == "")
        XCTAssertEqual(ids(composer), [])
    }

    // Quotes alone

    func testQuotesAloneAreKeptAndAreNoDraft() async throws {
        let composer = try await open().model.writing.composer
        _ = composer.choose(quote("quoted1"))
        type(" ", composer)
        XCTAssertFalse(isMarked())
        XCTAssertEqual(account.lostTexts(), [])
        try await pause()
        has("quoted1")
        try await restart()
        try await waitUntil("read \(disk.calls) \(account.lostTexts())") {
            disk.count(.read) > 0 && account.lostTexts().isEmpty
        }
        XCTAssertFalse(isMarked())
        let after = try await open().model.writing.composer
        try await waitUntil("back") { ids(after) == ["quoted1"] }
        XCTAssertTrue(after.text == "")
        XCTAssertFalse(after.canSend)
        after.removeQuote("quoted1")
        try await pause()
        XCTAssertEqual(disk.names, [])
    }

    /// Nor of somebody whom the server has signed out.
    func testQuotesAloneOfNobodyAreNoQuestion() async throws {
        let composer = try await open().model.writing.composer
        _ = composer.choose(quote("quoted1"))
        try await pause()
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty && account.state.me == nil }
        XCTAssertEqual(account.lostTexts(), [])
        has("quoted1")
    }

    // What has to go

    func testNothingOfAnEncryptedRoomIsOnTheDisk() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        _ = composer.choose(quote("quoted1"))
        try await pause()
        has("quoted1")
        try room.publish(Records.timeline(version: 50, encrypted: true))
        try await waitUntil("no file") { disk.names.isEmpty }
        _ = composer.choose(quote("quoted2"))
        try await pause()
        XCTAssertEqual(disk.names, [])
        XCTAssertEqual(ids(composer), ["quoted1", "quoted2"])
    }

    /// Nobody knows whether the room is encrypted: nothing new is written, and what the person took away goes.
    func testWhatIsTakenAwayInARoomOfWhichNothingIsKnownGoes() async throws {
        for isText in [true, false] {
            let (model, room) = try await open()
            let composer = model.writing.composer
            type("Walnuts", composer)
            _ = composer.choose(quote("quoted1"))
            try await pause()
            try room.publish(
                Records.timeline(
                    version: room.snapshot().version + 1, send: .encryptionRequired(block: .roomUnknown)))
            try await waitUntil("known") { model.header?.send != .allowed }
            if isText { type("", composer) } else { composer.removeQuote("quoted1") }
            try await pause()
            has("Walnuts", !isText)
            has("quoted1", isText)
            type("", composer)
            composer.removeQuote("quoted1")
            leave()
            try await pause()
            XCTAssertEqual(disk.names, [])
            try await restart()
            try await ready()
        }
    }

    /// The same with one of several quotes: the others stay.
    func testOneOfTwoTakenAwayWhereNothingIsKnown() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        type("Walnuts", composer)
        for id in ["quoted1", "quoted2"] { _ = composer.choose(quote(id)) }
        try await pause()
        try room.publish(
            Records.timeline(version: room.snapshot().version + 1, send: .encryptionRequired(block: .roomUnknown)))
        try await waitUntil("known") { model.header?.send != .allowed }
        // In one pause: nothing new comes in with the one that goes.
        composer.removeQuote("quoted1")
        _ = composer.choose(quote("quoted3"))
        try await pause()
        for (id, isThere) in [("quoted1", false), ("quoted2", true), ("quoted3", false)] { has(id, isThere) }
        has("Walnuts")
        try await restart()
        try await waitUntil("marked") { isMarked() }
        let after = try await open().model.writing.composer
        XCTAssertTrue(after.text == "Walnuts")
        XCTAssertEqual(ids(after), ["quoted2"])
    }

    func testTheEndOfTheSessionKeepsThemForTheSamePersonAlone() async throws {
        let composer = try await open().model.writing.composer
        _ = composer.choose(quote("quoted1"))
        type("Walnuts", composer)
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty && account.state.me == nil }
        XCTAssertEqual(ids(composer), [])
        try await written()
        has("quoted1")
        a.set(Records.state(20, phase: .signedIn, connection: .online, user: "alice"))
        a.set(list(20, "general", "random"))
        try a.publish()
        try await waitUntil("signed in") { account.state.me?.userId == "alice" }
        let after = try await open().model.writing.composer
        try await waitUntil("back") { after.text == "Walnuts" }
        XCTAssertEqual(ids(after), ["quoted1"])
        await account.signOut()
        XCTAssertEqual(ids(after), [])
        XCTAssertEqual(disk.names, [])
    }
}
