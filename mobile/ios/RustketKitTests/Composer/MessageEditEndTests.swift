import RustketCore
import XCTest

@testable import RustketKit

/// How the edit of a message ends, and what becomes of it when the room is left or changes. As in `MessageEditTests`.
@MainActor
final class MessageEditEndTests: EditTestCase {
    private static let changedText = Texts.english.resolve(L10n.mobile_composer_edit_changed)

    override func setUp() async throws {
        try await super.setUp()
        try await enter()
    }

    // Ending

    func testAnUnchangedEditEndsAtOnceAndAChangedOneAsks() async throws {
        try await begin()
        model.endEdit()
        shows("", edit: false)
        try await begin()
        change("new")
        model.endEdit()
        let first = try XCTUnwrap(edit.question)
        XCTAssertEqual(first.kind, .discard)
        XCTAssertEqual(
            [first.title, first.text, first.yes, first.no].map(Texts.english.resolve),
            [
                L10n.admin_unsaved_title, L10n.mobile_composer_unsaved_edit, L10n.mobile_composer_discard_edit,
                L10n.mobile_composer_keep_editing,
            ].map(Texts.english.resolve))
        model.answer(first.id, yes: false)
        shows("new", edit: true)
        // An answer that comes late, to a question from before.
        model.endEdit()
        model.answer(first.id, yes: true)
        shows("new", edit: true)
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        shows("", edit: false)
        XCTAssertEqual(edits.saves.count, 0)
    }

    func testAnotherEditAndAQuoteWaitForTheYes() async throws {
        edits.onSource { $0 == "m" ? "old" : "other" }
        try await begin()
        change("new")
        for yes in [false, true] {
            model.edit("n")
            try await waitUntil("the question") { edit.question != nil }
            shows("new", edit: true)
            model.answer(try XCTUnwrap(edit.question).id, yes: yes)
        }
        XCTAssertEqual(edit.message, "n")
        XCTAssertEqual(room.count("source n"), 2, "once for each choice")
        shows("other", edit: true)
        // Unchanged: at once.
        XCTAssertNotNil(model.quote("q"))
        shows("", edit: false)
        XCTAssertEqual(composer.quotes.map(\.id), ["q"])
        composer.removeQuote("q")
        try await begin()
        change("new")
        XCTAssertNil(model.quote("q"))
        XCTAssertEqual(composer.quotes, [])
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        XCTAssertEqual(composer.quotes.map(\.id), ["q"])
        shows("", edit: false)
    }

    func testTheQuestionGoesWithItsRoomAndItsEdit() async throws {
        try await begin()
        change("new")
        let gate = edits.hold()
        field.send()
        model.endEdit()
        XCTAssertNotNil(edit.question)
        gate.open()
        try await answered()
        XCTAssertNil(edit.question)
        XCTAssertFalse(edit.isOpen)
        try await begin()
        change("new")
        model.endEdit()
        leaveRoom()
        XCTAssertNil(edit.question)
        try await enter()
        XCTAssertNil(edit.question)
        shows("new", edit: true)
    }

    /// The answer to a save that was given up says nothing of the next edit; only that it may stand there is said.
    func testACancelledSavesLateAnswerLeavesTheNextEditOfTheSameMessageAlone() async throws {
        let ends: [(error: (any Error)?, says: String?)] = [
            (nil, nil), (FfiError.Refused(refusal: .notAllowed), nil),
            (FfiError.Timeout, "Edit: The server did not confirm this. It may have been done all the same."),
        ]
        for (index, end) in ends.enumerated() {
            try await begin()
            change("new")
            let gate = edits.hold(end.error)
            field.send()
            model.endEdit()
            model.answer(try XCTUnwrap(edit.question).id, yes: true)
            shows("", edit: false)
            try await begin()
            field.type("er")
            XCTAssertFalse(model.canSaveEdit)
            gate.open()
            try await answered()
            shows("older", edit: true)
            XCTAssertTrue(edit.isChanged)
            field.rested()
            try await waitUntil("it works again") { model.canSaveEdit }
            XCTAssertNil(edit.error)
            XCTAssertEqual(told(), end.says, "end \(index)")
            model.endEdit()
            model.answer(try XCTUnwrap(edit.question).id, yes: true)
        }
    }

    // Leaving

    func testAChangedEditWaitsInTheRoomWhenItIsLeftWithoutTheQuestion() async throws {
        field.type("a draft")
        try await begin()
        change("new")
        leaveRoom()
        XCTAssertNil(told())
        XCTAssertTrue(isMarked())
        try await enter()
        shows("new", edit: true)
        XCTAssertEqual(room.count("source m"), 0)
        try await save()
        shows("a draft", edit: false)
    }

    func testAnUnchangedEditEndsWithTheRoom() async throws {
        try await begin()
        XCTAssertFalse(isMarked())
        leaveRoom()
        try await enter()
        shows("", edit: false)
    }

    func testAnEditSavedJustBeforeLeavingTheRoomEndsWithItsAnswer() async throws {
        try await begin()
        change("new")
        let (gate, room) = (edits.hold(), room!)
        field.send()
        leaveRoom()
        XCTAssertTrue(isMarked())
        gate.open()
        try await answered()
        try await waitUntil("detached") { room.count("detach") == 1 }
        XCTAssertFalse(isMarked())
        XCTAssertNil(told())
        try await enter()
        shows("", edit: false)
        XCTAssertEqual(room.edits.saves.count, 1)
    }

    func testAFailureIsToldWhereverThePersonIsAndStandsInTheRoom() async throws {
        try await begin()
        change("new")
        let gate = edits.hold(FfiError.Refused(refusal: .changedMeanwhile))
        field.send()
        leaveRoom()
        gate.open()
        let sentence = try await toldSoon()
        XCTAssertEqual(sentence, "Lounge (Server a): Edit: \(Self.changedText)")
        try await enter()
        shows("new", edit: true)
        XCTAssertEqual(error(), Self.changedText)
        try await save()
        XCTAssertNil(edits.saves.last?.base)
    }

    // The room

    /// Nothing plain leaves: the text stays, and only the person ends the edit.
    func testARoomThatWasEncryptedOrClosedMeanwhileKeepsTheText() async throws {
        try await begin()
        change("new")
        let states: [(SendAvailability, Bool)] = [
            (.allowed, true), (.encryptionRequired(block: .locked), true),
            // It is not known whether the room is encrypted.
            (.encryptionRequired(block: .roomUnknown), false),
            (.askUnencrypted(why: .roomOff, keyLocked: false), false),
        ]
        for (send, encrypted) in states {
            try await publish(send: send, encrypted: encrypted)
            saveEdit()
            try await answered()
            XCTAssertEqual(edits.saves.count, 0)
            XCTAssertNotNil(model.composerNote)
            if send == .allowed { XCTAssertEqual(model.composerNote?.text, L10n.mobile_refusal_encrypted) }
            XCTAssertTrue(edit.isOpen && edit.text == "new")
        }
        try await publish(send: .readOnly)
        edits.fail(FfiError.Refused(refusal: .roomNotWritable))
        saveEdit()
        try await saves(1)
        try await answered()
        XCTAssertTrue(edit.isOpen && edit.text == "new")
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        XCTAssertFalse(edit.isOpen)
    }

    func testAMessageDeletedElsewhereLeavesTheText() async throws {
        try await begin()
        change("new")
        try await publish([next, Records.message("m", at: 10, revision: 9, body: .removed, mine: true)])
        shows("new", edit: true)
        edits.fail(FfiError.Refused(refusal: .messageGone))
        try await save()
        XCTAssertEqual(error(), Texts.english.resolve(L10n.mobile_refusal_message_gone))
        shows("new", edit: true)
    }

    // What is printed

    func testNeitherAValueNorALineNamesTheMessageOrTheText() async throws {
        edits.onSource { _ in "SECRETBASE" }
        model.edit("m")
        try await waitUntil("the edit") { edit.isOpen }
        field.type("SECRETTEXT")
        edits.fail(FfiError.Timeout)
        try await save()
        model.endEdit()
        var printed = log.lines.joined()
        let values: [Any] = [
            model!, model.writing, edit, edit.question as Any, edit.kept, field as Any,
            MessageChange.edit("SECRETTEXT", base: "SECRETBASE"),
            EditNext.edit("SECRETTEXT", source: "SECRETTEXT", atMs: nil),
        ]
        for value in values.dropLast(3) + values.suffix(2) {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("SECRET"))
    }

    // What the person has chosen meanwhile

    func testAChoiceMadeDuringASaveIsCarriedOutWhenTheSaveIsDone() async throws {
        for isQuote in [true, false] {
            try await begin()
            change("new")
            let gate = edits.hold()
            field.send()
            if isQuote { XCTAssertNil(model.quote("q")) } else { model.edit("n") }
            try await waitUntil("the question") { edit.question != nil }
            gate.open()
            try await answered()
            XCTAssertNil(edit.question)
            XCTAssertEqual(edit.message, isQuote ? nil : "n")
            XCTAssertEqual(composer.quotes.map(\.id), ["q"], "the choice is gone without a word")
        }
    }

    func testAChoiceMadeDuringASaveThatFailsIsAskedAboutStill() async throws {
        try await begin()
        change("new")
        let gate = edits.hold(FfiError.Refused(refusal: .notAllowed))
        field.send()
        model.quote("q")
        gate.open()
        try await answered()
        shows("new", edit: true)
        XCTAssertNotNil(edit.error)
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        shows("", edit: false)
        XCTAssertEqual(composer.quotes.map(\.id), ["q"])
    }

    func testAChangedEditIsNotThrownAwayForOneThatCannotBegin() async throws {
        try await begin()
        change("new")
        edits.onSource { _ in throw FfiError.Refused(refusal: .messageLocked) }
        model.edit("n")
        XCTAssertNil(edit.question)
        let sentence = try await toldSoon()
        XCTAssertTrue(sentence.hasPrefix("Edit: "))
        shows("new", edit: true)
        XCTAssertNil(edit.question)
        // One that can is asked about, and gone by the time of the yes.
        edits.onSource { _ in "other" }
        model.edit("n")
        try await waitUntil("the question") { edit.question != nil }
        try await publish([own, theirs])
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        XCTAssertEqual(told(), Texts.english.resolve(L10n.mobile_refusal_message_gone))
        shows("new", edit: true)
        _ = log.taken()
    }

    func testAChangedEditIsNotThrownAwayForAQuoteThatHasNoRoom() async throws {
        let quotes = (0..<QuoteRules.most).map { Quote(id: "x\($0)", atMs: nil, words: nil) }
        composer.restore(Written(text: "", quotes: quotes))
        try await begin()
        change("new")
        XCTAssertNil(model.quote("q"))
        XCTAssertNil(edit.question)
        XCTAssertEqual(
            told(), Texts.english.resolve(L10n.mobile_composer_quote_limit(count: Int64(QuoteRules.most))))
        shows("new", edit: true)
    }

    /// Only the question about the deletion goes with the message.
    func testTheQuestionAboutTheChangesStaysWithoutTheMessage() async throws {
        try await begin()
        change("new")
        model.endEdit()
        try await publish([next])
        XCTAssertEqual(edit.question?.kind, .discard)
    }

    // A message under an edit

    func testAMessageThatComesBackUnderAnEditIsTold() async throws {
        let gate = hold(room, .MessageTooLong(max: 3))
        field.type("Hazelnuts")
        field.send()
        try await waitUntil("called") { room.count("send") == 1 }
        try await begin()
        gate.open()
        let sentence = try await toldSoon()
        XCTAssertEqual(
            sentence, Texts.english.resolve(L10n.mobile_room_left_not_sent(room: "Lounge (Server a)")))
        XCTAssertNil(model.composerNote)
        try await quietWindow(0.02)
        XCTAssertNil(told(), "told twice")
        model.endEdit()
        shows("Hazelnuts", edit: false)
        XCTAssertEqual(model.composerNote?.kind, .error)
        XCTAssertNil(told())
        _ = log.taken()
    }

    func testAMessageFromBeforeThatComesBackUnderAnEditIsTold() async throws {
        let texts = KeptTexts(
            user: "alice", messages: [.init(chat: Chat(rid: "general"), id: "x1", text: "Hazelnuts", at: 1)],
            edits: [Chat(rid: "general"): [kept("m", "old", "Pecans")]])
        try await restart { try put(texts) }
        try await waitUntil("read") { isMarked() }
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { model.phase == .open && a.opened.count == 1 }
        let room = try XCTUnwrap(a.opened.last)
        room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        try room.publish(Records.timeline([own], version: 500))
        let field = FakeField(model.writing, clock: clock)
        defer { field.ends() }
        try await waitUntil("back") { model.writing.composer.text == "Hazelnuts" }
        XCTAssertTrue(field.shown == "Pecans")
        _ = try await toldSoon()
    }

    /// A row that says itself that it failed is seen, whoever has the field.
    func testARowThatFailsUnderAnEditIsNotToldBesides() async throws {
        try await begin()
        try await publish([own, next, theirs, sending("x")])
        try await publish([own, next, theirs, failed("x")])
        try await quietWindow(0.02)
        XCTAssertNil(told())
    }

    func testARefusedSourceNamesTheRoomThatIsCovered() async throws {
        let gate = Gate()
        edits.onSource { _ in
            await gate.pass()
            throw FfiError.Refused(refusal: .messageLocked)
        }
        model.edit("m")
        try await waitUntil("asked") { room.count("source m") == 1 }
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        gate.open()
        let said = try await toldSoon()
        XCTAssertTrue(said.hasPrefix("Lounge (Server a): "))
        _ = log.taken()
    }
}
