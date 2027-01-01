import RustketCore
import XCTest

@testable import RustketKit

/// A tap counts only for the text and the sentence that the button was drawn for, and not right after another one came
/// in its place.
@MainActor
final class EditButtonTests: EditTestCase {
    private static let changedText = Texts.english.resolve(L10n.mobile_composer_edit_changed)

    private var button: FieldTap { model.writing.button }
    private func rest() { clock.advance(by: FieldTap.rest) }

    /// Somebody has changed the message: the core says so once, and takes the text without a `base`.
    private func changedElsewhere() {
        edits.onSave { if $0.base != nil { throw FfiError.Refused(refusal: .changedMeanwhile) } }
    }

    // Two taps at once

    func testADoubleTapOnSaveDoesNotSendTheDraft() async throws {
        try await enter()
        field.type("a draft that is not finished")
        try await begin()
        field.send()
        try await waitUntil("ended") { !edit.isOpen }
        field.tap()
        try await quietWindow(0.05)
        XCTAssertEqual(room.texts.count, 0, "the draft went out")
        shows("a draft that is not finished", edit: false)
        XCTAssertNil(composer.error)
        XCTAssertNil(told())
        field.send()
        try await waitUntil("sent") { room.texts.count == 1 }
    }

    func testADoubleTapOnSaveDoesNotReplaceWhatNobodyHasSeen() async throws {
        try await enter()
        try await begin()
        change("mine")
        changedElsewhere()
        field.send()
        try await waitUntil("said") { edit.failures == 1 }
        field.tap()
        try await quietWindow(0.05)
        XCTAssertEqual(edits.saves.count, 1, "the other text is replaced within one double tap")
        shows("mine", edit: true)
        XCTAssertEqual(error(), Self.changedText)
        try await save()
        XCTAssertNil(edits.saves.last?.base)
        shows("", edit: false)
    }

    /// Its sentence stands there as the page opens.
    func testAPageWhoseEditReplacesWhateverIsThereRestsTheButton() async throws {
        try await restart {
            try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): [kept("m", nil, "Pecans")]]))
        }
        try await waitUntil("read") { isMarked() }
        try await enter()
        XCTAssertEqual(edit.failures, 1)
        field.tap()
        clock.advance(by: FieldTap.rest - .milliseconds(1))
        field.tap()
        XCTAssertEqual(edit.failures, 1)
        try await quietWindow(0.05)
        XCTAssertEqual(edits.saves.count, 0, "replaced before anybody could read it")
        try await save()
        XCTAssertEqual(edits.saves.count, 1)
    }

    // A page that is drawn late

    /// A quick save draws no ring, and is known at once as one that takes no tap.
    func testTheRingOfASaveComesAfterAWhile() async throws {
        try await enter()
        try await begin()
        change("mine")
        let gate = edits.hold()
        field.send()
        XCTAssertTrue(model.isSavingEdit)
        XCTAssertFalse(model.hasEditRing || model.canSaveEdit)
        try await waitUntil("the clock") { clock.waits.contains(OutLine.quick) }
        clock.advance(by: OutLine.quick - .milliseconds(1))
        try await quietWindow(0.05)
        XCTAssertFalse(edit.hasRing)
        clock.advance(by: .milliseconds(1))
        try await waitUntil("the ring") { edit.hasRing }
        XCTAssertTrue(model.hasEditRing)
        gate.open()
        try await waitUntil("ended") { !edit.isOpen }
        XCTAssertFalse(model.hasEditRing || edit.hasRing)
    }

    func testATapOnAButtonThatWasDrawnForAnotherText() async throws {
        try await enter()
        field.type("a draft")
        let send = button
        try await begin()
        change("new")
        let save = button
        XCTAssertNotEqual(send, save)
        rest()
        field.drawn = send
        field.tap()
        XCTAssertFalse(edit.isSaving, "\"Send\" has saved")
        shows("new", edit: true)
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        rest()
        field.drawn = save
        field.tap()
        try await quietWindow(0.02)
        XCTAssertEqual(room.texts.count, 0, "\"Save\" has sent")
        shows("a draft", edit: false)
    }

    func testATapOfSomebodyWhoHasNotSeenThatTheMessageWasChanged() async throws {
        try await enter()
        try await begin()
        change("mine")
        let before = button
        changedElsewhere()
        try await save()
        rest()
        field.drawn = before
        field.tap()
        try await quietWindow(0.02)
        XCTAssertEqual(edits.saves.count, 1)
        field.drawn = nil
        try await save()
        XCTAssertEqual(edits.saves.count, 2)
    }

    func testABlankFieldAsksOnlyForTheEditThatItsButtonWasDrawnFor() async throws {
        try await enter()
        let send = button
        try await begin()
        change(" ")
        model.saveEdit(for: button)
        XCTAssertNil(edit.question, "it rests")
        rest()
        model.saveEdit(for: send)
        model.saveEdit(for: nil)
        XCTAssertNil(edit.question)
        model.saveEdit(for: button)
        XCTAssertEqual(edit.question?.kind, .delete)
    }

    // The rest

    /// One value for "Send" and "Save", which ends by itself.
    func testTheButtonRestsAfterEachChangeOfOwnerAndEachFailure() async throws {
        try await enter()
        XCTAssertNil(model.writing.restsUntil, "a new page")
        func rests(_ what: String, line: UInt = #line) async throws {
            XCTAssertEqual(model.writing.restsUntil, clock.now + FieldTap.rest, what, line: line)
            XCTAssertFalse(model.canSaveEdit, what, line: line)
            clock.advance(by: FieldTap.rest - .milliseconds(1))
            XCTAssertFalse(model.writing.takes(button), what, line: line)
            clock.advance(by: .milliseconds(1))
            XCTAssertTrue(model.writing.takes(button), what, line: line)
            try await waitUntil("on by itself, \(what)") { model.writing.restsUntil == nil }
            XCTAssertEqual(model.canSaveEdit, edit.isOpen, what, line: line)
        }
        try await begin()
        try await rests("an edit")
        field.type("er")
        XCTAssertNil(model.writing.restsUntil, "typing")
        edits.fail(FfiError.NotConnected)
        try await save()
        try await rests("a failed save")
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        try await rests("the draft")
        room.onSend { _ in throw FfiError.MessageTooLong(max: 3) }
        field.type("Hazelnuts")
        field.send()
        try await waitUntil("back") { composer.failures == 1 }
        try await rests("a message that came back")
    }

    // The leave to replace

    func testAnEditThatGoesOnAfterItReplacedATextIsAskedAgain() async throws {
        try await enter()
        try await begin()
        change("mine ")
        changedElsewhere()
        try await save()
        XCTAssertEqual(error(), Self.changedText)
        let gate = edits.hold()
        field.send()
        field.type(" and more")
        gate.open()
        try await answered()
        XCTAssertTrue(edit.isOpen)
        // Somebody changes the message again.
        changedElsewhere()
        try await save()
        // As the core has trimmed it: with the space its own text would be somebody else's.
        XCTAssertTrue(edits.saves.last?.base == "mine")
        XCTAssertEqual(error(), Self.changedText)
        shows("mine  and more", edit: true)
    }

    func testATextWithoutTheWhiteSpaceAtItsEnds() async throws {
        XCTAssertEqual(FieldRules.trimmed(" \n one two\u{A0}\n"), "one two")
        XCTAssertEqual(FieldRules.trimmed(" \n"), "")
    }
}
