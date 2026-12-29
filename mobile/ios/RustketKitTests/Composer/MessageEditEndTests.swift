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
                L10n.admin_unsaved_title, L10n.mobile_composer_unsaved_edit, L10n.account_revert,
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
        model.edit("n")
        XCTAssertEqual(room.count("source n"), 0)
        model.answer(try XCTUnwrap(edit.question).id, yes: false)
        XCTAssertEqual(edit.message, "m")
        model.edit("n")
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        try await waitUntil("the other") { edit.message == "n" }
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
            XCTAssertTrue(model.canSaveEdit)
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
        XCTAssertEqual(sentence, "general (Server a): Edit: \(Self.changedText)")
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
            (.askUnencrypted(why: .roomOff, keyLocked: false), false),
        ]
        for (send, encrypted) in states {
            try await publish(send: send, encrypted: encrypted)
            model.saveEdit()
            try await answered()
            XCTAssertEqual(edits.saves.count, 0)
            XCTAssertNotNil(edit.error)
            XCTAssertTrue(edit.isOpen && edit.text == "new")
        }
        try await publish(send: .readOnly)
        edits.fail(FfiError.Refused(refusal: .roomNotWritable))
        model.saveEdit()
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
            MessageChange.edit("SECRETTEXT", base: "SECRETBASE"), EditNext.edit("SECRETTEXT", atMs: nil),
        ]
        for value in values.dropLast(3) + values.suffix(2) {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("SECRET"))
    }
}
