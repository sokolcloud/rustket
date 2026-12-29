import RustketCore
import XCTest

@testable import RustketKit

/// The edit of a message in its room. Those that Android has too stand under its names (`MessageActionsTest`,
/// `RoomSessionTest`).
@MainActor
final class MessageEditTests: EditTestCase {
    private static let changedText = Texts.english.resolve(L10n.mobile_composer_edit_changed)

    override func setUp() async throws {
        try await super.setUp()
        try await enter()
    }

    // How it begins

    func testAnEditTakesTheFieldAndKeepsTheDraftAndTheReplyAside() async throws {
        field.type("a draft")
        model.quote("q")
        let quotes = composer.quotes
        XCTAssertEqual(quotes.count, 1)
        try await begin()
        shows("old", edit: true)
        XCTAssertEqual(edit.begun, 1)
        XCTAssertTrue(composer.text == "a draft")
        XCTAssertEqual(composer.quotes, quotes)
        change("new")
        XCTAssertTrue(composer.text == "a draft")
        try await save()
        shows("a draft", edit: false)
        XCTAssertEqual(composer.quotes, quotes)
        XCTAssertEqual(edits.saves, [.init(message: "m", text: "new", base: "old")])
        XCTAssertEqual(room.texts.count, 0)
        XCTAssertNil(told())
    }

    /// The versions of the two are counted apart: the first write goes in whatever stood there.
    func testTheFieldTakesTheTextOfItsNewOwnerWhateverItsVersion() async throws {
        for _ in 0..<20 { field.type("x") }
        for _ in 0..<5 { composer.restore(Written("from before")) }
        let version = field.version
        try await begin()
        XCTAssertLessThan(edit.version, version)
        shows("old", edit: true)
        for _ in 0..<40 {
            field.type("y")
            edit.restore([])
        }
        let draft = composer.text
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        shows(draft, edit: false)
        field.type("!")
        shows(draft + "!", edit: false)
    }

    func testAWordBelongsWholeToTheOwnerThatItWasTypedFor() async throws {
        field.type("a ")
        field.compose("wor")
        let gate = Gate()
        edits.onSource { _ in
            await gate.pass()
            return "old"
        }
        model.edit("m")
        field.compose("d")
        gate.open()
        try await waitUntil("the edit") { edit.isOpen }
        shows("old", edit: true)
        XCTAssertTrue(composer.text == "a word")
        field.type(" ")
        field.compose("tex")
        XCTAssertTrue(edit.isChanged)
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        shows("a word", edit: false)
        try await begin()
        shows("old", edit: true)
    }

    func testAWordThatIsBeingComposedIsSavedWithTheRest() async throws {
        try await begin()
        field.type(" ")
        field.compose("word")
        try await save()
        XCTAssertTrue(edits.saves.first?.text == "old word")
        shows("", edit: false)
    }

    /// The field is asked for with each choice, and not by an edit from the disk.
    func testEachEditTakenIsSeenAndARestoredOneIsNone() async throws {
        try await begin()
        model.edit("m")
        XCTAssertEqual(edit.begun, 2)
        change("new")
        try await pause()
        try await end()
        try await start()
        try await ready()
        try await enter()
        shows("new", edit: true)
        XCTAssertEqual(edit.begun, 0)
    }

    func testEditChosenAgainKeepsWhatTheEditBeganWith() async throws {
        try await begin()
        change("new")
        edits.onSource { _ in "changed elsewhere" }
        model.edit("m")
        shows("new", edit: true)
        XCTAssertEqual(room.count("source m"), 1)
        XCTAssertNil(edit.question)
        try await save()
        XCTAssertTrue(edits.saves.first?.base == "old")
    }

    func testASecondTapWhileTheTextIsAskedForDoesNothing() async throws {
        let gate = Gate()
        edits.onSource { _ in
            await gate.pass()
            return "old"
        }
        model.edit("m")
        model.edit("m")
        model.edit("n")
        gate.open()
        try await waitUntil("the edit") { edit.isOpen }
        XCTAssertEqual(edit.message, "m")
        XCTAssertEqual(room.calls.filter { $0.hasPrefix("source") }, ["source m"])
        XCTAssertEqual(edit.begun, 1)
    }

    func testARefusedSourceSaysWhyAndLeavesTheComposer() async throws {
        field.type("a draft")
        edits.onSource { _ in throw FfiError.Refused(refusal: .notAllowed) }
        model.edit("m")
        let sentence = try await toldSoon()
        XCTAssertTrue(sentence.hasPrefix("Edit: "))
        shows("a draft", edit: false)
        // It can be asked for again.
        edits.onSource { _ in "old" }
        try await begin()
    }

    func testATextThatComesAfterTheRoomWasLeftOpensNothing() async throws {
        let gate = Gate()
        edits.onSource { _ in
            await gate.pass()
            return "old"
        }
        model.edit("m")
        try await waitUntil("asked") { room.count("source m") == 1 }
        let edit = edit
        leaveRoom()
        try await enter()
        gate.open()
        try await quietWindow(0.02)
        XCTAssertFalse(edit.isOpen)
        // The page of now can ask.
        try await begin()
    }

    func testNothingBeginsWhereNobodyWrites() async throws {
        try await publish(send: .readOnly)
        model.edit("m")
        XCTAssertEqual(told(), "Edit failed", "it ends with a word")
        try await publish(encrypted: true)
        model.edit("m")
        XCTAssertEqual(told(), "Edit failed")
        XCTAssertEqual(room.count("source m"), 0)
        try await publish([next, Records.message("m", at: 10, revision: 9, body: .removed, mine: true)])
        model.edit("m")
        XCTAssertEqual(room.count("source m"), 0)
        XCTAssertEqual(told(), Texts.english.resolve(L10n.mobile_refusal_message_gone))
    }

    // Saving

    func testASaveTakesOneCallAndEachOutcomeKeepsOrEndsTheEdit() async throws {
        let refused = FfiError.Refused(refusal: .notAllowed)
        let unsure = Texts.english.resolve(L10n.mobile_composer_edit_maybe_saved)
        let ends: [(error: any Error, says: String, isUnsure: Bool, base: String?)] = [
            (FfiError.Refused(refusal: .changedMeanwhile), Self.changedText, false, nil),
            (
                FfiError.NotConnected,
                Texts.english.resolve(ChangeFailure.why(FfiError.NotConnected, send: .allowed)), false,
                "old"
            ),
            (FfiError.Timeout, unsure, true, "old"), (NoFfiError(), unsure, true, "old"),
            (refused, Texts.english.resolve(ChangeFailure.why(refused, send: .allowed)), false, "old"),
            (
                FfiError.Refused(refusal: .catchingUp),
                Texts.english.resolve(L10n.mobile_composer_edit_catching_up), false, "old"
            ),
        ]
        for (index, end) in ends.enumerated() {
            try await begin()
            change("new")
            let (before, failures) = (edits.saves.count, edit.failures)
            let gate = edits.hold(end.error)
            field.send()
            shows("new", edit: true)
            XCTAssertTrue(edit.isSaving)
            XCTAssertFalse(model.canSaveEdit)
            field.send()
            try await saves(before + 1)
            gate.open()
            try await answered()
            XCTAssertEqual(edits.saves.count, before + 1, "end \(index)")
            shows("new", edit: true)
            XCTAssertFalse(edit.isSaving)
            field.rested()
            try await waitUntil("it works again") { model.canSaveEdit }
            XCTAssertEqual(edit.isUnsure, end.isUnsure, "end \(index)")
            XCTAssertEqual(error(), end.says, "end \(index)")
            XCTAssertEqual(edit.failures, failures + 1, "end \(index)")
            XCTAssertNil(told(), "end \(index): it stands over the field")
            edits.onSave { _ in }
            try await save()
            XCTAssertTrue(edits.saves.last == .init(message: "m", text: "new", base: end.base), "end \(index)")
            shows("", edit: false)
            XCTAssertNil(edit.error)
        }
    }

    func testAnEditChangedElsewhereIsSaidOnceAndThenReplaced() async throws {
        try await begin()
        change("new")
        edits.fail(FfiError.Refused(refusal: .changedMeanwhile))
        try await save()
        XCTAssertEqual(error(), Self.changedText)
        // The next key takes the sentence away.
        field.type("er")
        XCTAssertNil(edit.error)
        edits.fail(FfiError.Timeout)
        try await save()
        edits.onSave { _ in }
        try await save()
        XCTAssertEqual(edits.saves.map(\.base), ["old", nil, nil])
        shows("", edit: false)
    }

    func testAnEditSavedAgainAfterALostAnswerEnds() async throws {
        try await begin()
        change("new")
        edits.fail(FfiError.Timeout)
        try await save()
        XCTAssertTrue(edit.isUnsure)
        edits.onSave { _ in }
        try await save()
        XCTAssertEqual(edits.saves.map(\.base), ["old", "old"])
        shows("", edit: false)
        XCTAssertNil(told())
    }

    /// What was typed after the tap is a new change of the same edit, of the text that was saved.
    func testWhatIsTypedWhileItIsSavedIsANewChange() async throws {
        try await begin()
        change("new")
        let gate = edits.hold()
        field.send()
        field.type(" and more")
        gate.open()
        try await answered()
        shows("new and more", edit: true)
        XCTAssertTrue(edit.isChanged)
        for _ in " and more" { field.deleteLast() }
        XCTAssertFalse(edit.isChanged)
        field.type("est")
        try await save()
        XCTAssertEqual(edits.saves.map(\.text), ["new", "newest"])
        XCTAssertEqual(edits.saves.map(\.base), ["old", "new"])
        shows("", edit: false)
    }

    func testABlankTextAsksAboutTheDeletionAndIsNeverSaved() async throws {
        try await begin()
        change(" \n")
        saveEdit()
        var question = try XCTUnwrap(edit.question)
        XCTAssertEqual(question.kind, .delete)
        model.answer(question.id, yes: false)
        XCTAssertNil(edit.question)
        XCTAssertEqual(room.count("delete m"), 0)
        shows(" \n", edit: true)
        saveEdit()
        question = try XCTUnwrap(edit.question)
        model.answer(question.id, yes: true)
        model.answer(question.id, yes: true)
        try await waitUntil("deleted") { !edit.isOpen }
        XCTAssertEqual(room.count("delete m"), 1)
        XCTAssertEqual(edits.saves.count, 0)
        shows("", edit: false)
    }

    func testADeleteOfAMessageThatIsGoneEndsTheQuestion() async throws {
        try await begin()
        change(" ")
        saveEdit()
        XCTAssertEqual(edit.question?.kind, .delete)
        try await publish([next])
        XCTAssertNil(edit.question)
        XCTAssertTrue(edit.isOpen)
    }

    /// The person's own deletion of the message takes the edit along, but not what was typed after the yes.
    func testADeletionEndsTheEditOfThatMessageAndNoOther() async throws {
        for (typed, isOpen) in [("", false), ("more", true)] {
            try await begin()
            change("new")
            let gate = Gate()
            room.onChange { _ in await gate.pass() }
            XCTAssertTrue(model.change("n", .delete))
            XCTAssertTrue(model.change("m", .delete))
            field.type(typed)
            gate.open()
            try await answered()
            XCTAssertEqual(edit.isOpen, isOpen)
        }
        shows("newmore", edit: true)
    }

    func testAMessageThatIsOnlyNotLoadedIsNotSaidToBeDeleted() async throws {
        try await publish([next], from: 20)
        edits.onSource { _ in throw FfiError.Refused(refusal: .messageGone) }
        model.edit("m", atMs: 10)
        let sentence = try await toldSoon()
        XCTAssertEqual(sentence, "Edit failed")
        XCTAssertFalse(edit.isOpen)
        // As it is asked for the message is there, and then the core begins anew.
        try await publish()
        edits.onSource { _ in "old" }
        try await begin()
        change("new")
        let gate = edits.hold(FfiError.Refused(refusal: .messageGone))
        field.send()
        try await saves(1)
        try await publish([next], from: 20)
        gate.open()
        try await answered()
        XCTAssertEqual(error(), "Edit failed")
        shows("new", edit: true)
    }

    func testTheBarSaysTheStartOfTheEditedTextBoundedHoweverLong() async throws {
        let long = String(repeating: "x", count: 300_000)
        XCTAssertEqual(MessageEdit.excerpt("\n  \nfirst\nsecond"), "first")
        XCTAssertEqual(MessageEdit.excerpt(long), long.prefix(80) + "…")
        XCTAssertNil(MessageEdit.excerpt(""))
        XCTAssertNil(MessageEdit.excerpt(String(repeating: " ", count: 10_000) + "late"))
        try await begin()
        change("new")
        XCTAssertTrue(edit.excerpt == "old")
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        XCTAssertNil(edit.excerpt)
    }

    // What a save leaves

    func testTheErrorOfAnEditGoesWithIt() async throws {
        try await begin()
        change("Pecans")
        edits.fail(FfiError.Refused(refusal: .notAllowed))
        try await save()
        XCTAssertNotNil(edit.error)
        model.edit("n")
        try await waitUntil("the question") { edit.question != nil }
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        XCTAssertEqual(edit.message, "n")
        XCTAssertNil(edit.error)
    }

    func testTheOldErrorGoesWithTheNextSave() async throws {
        try await begin()
        change("Pecans")
        edits.fail(FfiError.Refused(refusal: .notAllowed))
        try await save()
        XCTAssertNotNil(edit.error)
        let gate = edits.hold()
        field.send()
        try await saves(2)
        XCTAssertNil(edit.error)
        gate.open()
        try await answered()
    }

    func testTheOldTextTypedAgainDuringASaveIsAChange() async throws {
        try await begin()
        change("Pecans")
        let gate = edits.hold()
        field.send()
        try await saves(1)
        change("old")
        model.endEdit()
        XCTAssertTrue(edit.isOpen, "it goes without a question, and the message has the other text")
        XCTAssertNotNil(edit.question)
        gate.open()
        try await answered()
    }

    /// Nothing was changed: the old text is no change again. And what was not known of the save before is.
    func testAfterARefusalTheMessageHasItsOldText() async throws {
        try await begin()
        change("new")
        edits.fail(FfiError.Timeout)
        try await save()
        XCTAssertTrue(edit.isUnsure)
        edits.fail(FfiError.Refused(refusal: .notAllowed))
        try await save()
        XCTAssertFalse(edit.isUnsure)
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        try await begin()
        change("new")
        edits.fail(FfiError.Refused(refusal: .notAllowed))
        try await save()
        change("old")
        XCTAssertFalse(edit.isChanged)
    }

    func testNoEditBeginsInARoomThatWasEncryptedMeanwhile() async throws {
        let gate = Gate()
        edits.onSource { _ in
            await gate.pass()
            return "old"
        }
        model.edit("m")
        try await waitUntil("asked") { room.count("source m") == 1 }
        try await publish(encrypted: true)
        gate.open()
        try await quietWindow(0.05)
        XCTAssertFalse(edit.isOpen)
        XCTAssertNil(told())
    }
}
