import RustketCore
import XCTest

@testable import RustketKit

/// What was typed while a room was encrypted is neither in the file nor in the core's draft, also once the room is plain
/// again. No failure prints a text.
@MainActor
final class SecretTextsTests: SecretTestCase {
    /// The room is plain again, and the disk has had its time.
    private func plain(_ header: RoomHeader = agreed, _ rows: [MessageRow]? = nil) async throws {
        try await become(header, rows)
        try await pause()
        clock.advance(by: CoreDraft.pause)
        try await written()
    }

    /// Nowhere but in memory. `RoomHeader` of a plain room: the sentence over the field.
    private func isNowhere(_ words: String..., line: UInt = #line) async throws {
        try await pause()
        clock.advance(by: CoreDraft.pause)
        try await quietWindow(0.02)
        try await written()
        for word in words {
            has(word, false, line: line)
            XCTAssertFalse(room.drafts.contains { $0.contains(word) }, "the core's draft", line: line)
        }
    }

    /// Once the field was empty the next text is one as any other.
    private func isNewOnceEmpty(line: UInt = #line) async throws {
        change("")
        XCTAssertFalse(writing.textStaysHere, line: line)
        change("Zucchini")
        try await pause()
        has("Zucchini", line: line)
        clock.advance(by: CoreDraft.pause)
        try await waitUntil("the core has it, line \(line)") { room.drafts.last == "Zucchini" }
        XCTAssertNil(model.composerNote, line: line)
    }

    private var note: LocalizedText? { model.composerNote?.text }

    private func mine(_ mark: EncryptedMark? = nil) -> MessageRow {
        RowRecords.row(RowRecords.plain("old"), author: RowRecords.author(isMe: true), atMs: 10, encrypted: mark)
    }

    // A draft

    func testADraftStaysOffTheDiskAfterTheYes() async throws {
        for thread in [nil, "t"] {
            try await enterSecret(thread: thread)
            change("Walnuts")
            XCTAssertTrue(writing.textStaysHere)
            XCTAssertNil(model.composerNote, "encrypted all along: nothing is said at every letter")
            try await isNowhere("Walnuts")
            try await become(Self.asks)
            try await isNowhere("Walnuts")
            XCTAssertEqual(note, L10n.mobile_composer_kept_until_closed, "it stands beside the question")
            writing.agree(.roomOff)
            try await waitUntil("agreed") { writing.line == .field }
            field.type(" and pecans")
            try await isNowhere("Walnuts", "pecans")
            XCTAssertEqual(note, L10n.mobile_composer_kept_until_closed)
            XCTAssertTrue(writing.textStaysHere && composer.isKeptNowhere)
            try await isNewOnceEmpty()
            change("")
            leaveRoom()
        }
    }

    func testARoomThatTurnsSaysItOverTheStandingText() async throws {
        try await enter()
        change("Walnuts")
        try await pause()
        has("Walnuts")
        XCTAssertFalse(writing.textStaysHere)
        try await become(Self.secret)
        XCTAssertEqual(note, L10n.mobile_composer_kept_memory)
        try await isNowhereNow("Walnuts")
        change("")
        change("Pecans")
        XCTAssertNil(note)
        try await plain()
        try await isNowhereNow("Pecans")
    }

    /// As `isNowhere`, of a text that the core had before.
    private func isNowhereNow(_ word: String, line: UInt = #line) async throws {
        try await pause()
        try await written()
        has(word, false, line: line)
        XCTAssertEqual(room.drafts.last, "", line: line)
    }

    /// The page goes and comes back, and with it the field.
    func testADraftThatWaitsWithoutAPage() async throws {
        try await enterSecret()
        change("Walnuts")
        leaveRoom()
        try await enter()
        try await plain()
        XCTAssertTrue(field.text == "Walnuts")
        try await isNowhere("Walnuts")
        try await isNewOnceEmpty()
    }

    /// It came from the disk, and the room is encrypted by then.
    func testADraftFromTheFile() async throws {
        try await enter()
        change("Walnuts")
        try await pause()
        leaveRoom()
        try await end()
        let gate = disk.hold(.read)
        try await start()
        try encrypted(10)
        try await waitUntil("the list") { account.rooms.shown.row("general")?.encrypted == true }
        gate.open()
        try await waitUntil("read") { isMarked() }
        try encrypted(11, "general", false)
        try await enter()
        try await plain(Records.header())
        XCTAssertTrue(field.text == "Walnuts")
        try await isNowhere("Walnuts")
    }

    // A message

    /// From the tap until it is back, with what was typed since in front of which it stands.
    func testAMessageThatComesBack() async throws {
        for thread in [nil, "t"] {
            try await enterSecret(thread: thread)
            change("Walnuts")
            let gate = Gate()
            room.onSend { _ in await gate.pass() }
            field.send()
            try await waitUntil("at its call") { room.count("send") == 1 }
            try await plain()
            try await isNowhere("Walnuts")
            field.type("Pecans")
            try await pause()
            has("Pecans")
            gate.open()
            try await waitUntil("back") { composer.state == .ready }
            XCTAssertTrue(field.text == "Walnuts\nPecans")
            // The one text takes the other with it.
            try await pause()
            try await written()
            for word in ["Walnuts", "Pecans"] { has(word, false) }
            XCTAssertFalse(room.drafts.contains { $0.contains("Walnuts") })
            change("")
            leaveRoom()
        }
    }

    /// Its row has failed: our copy waits in memory.
    func testAMessageThatFailed() async throws {
        try await enterSecret()
        change("Walnuts")
        field.send()
        try await waitUntil("its row") { room.snapshot().onItsWay.count == 1 }
        let id = try XCTUnwrap(room.snapshot().onItsWay.first)
        try await waitUntil("noted") { composer.state == .waiting }
        try room.settle(id, Self.failure)
        try await waitUntil("failed") { composer.state == .ready }
        try await plain()
        try await isNowhere("Walnuts")
        // Nor does the next one lose anything by it.
        try await isNewOnceEmpty()
        try await isNowhere("Walnuts")
    }

    /// Typed while it was plain, and on its way when the room turned.
    func testAMessageUnderWhichTheRoomTurned() async throws {
        try await enter()
        change("Walnuts")
        let gate = Gate()
        room.onSend { _ in
            await gate.pass()
            throw FfiError.NotConnected
        }
        field.send()
        try await waitUntil("at its call") { room.count("send") == 1 }
        try await written()
        has("Walnuts")
        try await become(Self.secret)
        try await written()
        has("Walnuts", false)
        try await plain()
        has("Walnuts", false)
        gate.open()
        try await waitUntil("back") { composer.state == .ready }
        XCTAssertTrue(field.text == "Walnuts")
        try await isNowhere("Walnuts")
    }

    // An edit

    /// Its text is a secret wherever the room stands now.
    func testAnEditOfADecryptedMessage() async throws {
        try await enter()
        try await become(Self.agreed, [mine(.decrypted)])
        try await begin()
        XCTAssertTrue(writing.textStaysHere)
        change("Walnuts")
        try await isNowhere("Walnuts", "old")
        XCTAssertEqual(note, L10n.mobile_composer_kept_until_closed)
        // It is no other one for having been empty: the message's own text belongs to it.
        change("")
        change("Pecans")
        try await isNowhere("Pecans", "old")
        leaveRoom()
        try await enter()
        XCTAssertTrue(edit.isOpen && edit.text == "Pecans")
        try await isNowhere("Pecans", "old")
    }

    func testAnEditOfAMessageThatWasNotEncrypted() async throws {
        try await enter()
        try await become(Self.agreed, [mine()])
        try await begin()
        XCTAssertFalse(writing.textStaysHere)
        change("Walnuts")
        try await pause()
        has("Walnuts")
        XCTAssertNil(note)
    }

    /// Changed before the room turned, or only after it was plain again.
    func testAnEditUnderWhichTheRoomTurned() async throws {
        for isChanged in [true, false] {
            try await enter()
            try await begin()
            if isChanged {
                change("Walnuts")
                try await pause()
                has("Walnuts")
            }
            try await become(Self.secret)
            XCTAssertEqual(note, L10n.mobile_refusal_encrypted)
            try await plain()
            if !isChanged { change("Walnuts") }
            try await isNowhere("Walnuts", "old")
            XCTAssertEqual(note, L10n.mobile_composer_kept_until_closed)
            model.endEdit()
            if let question = edit.question { model.answer(question.id, yes: true) }
            XCTAssertFalse(edit.isOpen)
            // The next one is another one.
            try await begin("n")
            change("Zucchini")
            try await pause()
            has("Zucchini")
            model.endEdit()
            if let question = edit.question { model.answer(question.id, yes: true) }
            leaveRoom()
        }
    }

    // What the field gives

    func testWhatIsCopiedOutOfTheField() async throws {
        try await enter()
        XCTAssertFalse(writing.textStaysHere)
        for header in [Self.secret, Self.loading, Self.waiting, Self.asks] {
            try await become(header)
            XCTAssertTrue(writing.textStaysHere)
        }
        try await become(Self.agreed)
        XCTAssertFalse(writing.textStaysHere, "nothing stands there")
        // Nobody knows it: in doubt it stays.
        try await become(Records.header(send: .encryptionRequired(block: .roomUnknown)))
        XCTAssertTrue(writing.textStaysHere)
    }
}
