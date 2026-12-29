import RustketCore
import XCTest

@testable import RustketKit

/// Edits from the file: one that is read late, one that waits for another, and one whose message is not loaded.
@MainActor
final class LateEditsTests: EditTestCase {
    /// The page is open, and the file with these is read once the gate is.
    private func startLate(_ all: KeptTexts.Edit...) async throws -> Gate {
        try await end()
        try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): all]))
        let gate = disk.hold(.read)
        try await start()
        try await enter()
        return gate
    }

    private func begins(_ all: KeptTexts.Edit...) async throws {
        try await restart { try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): all])) }
        try await waitUntil("read") { isMarked() }
        try await enter()
    }

    // The field that somebody types in

    func testAnEditFromTheDiskDoesNotTakeTheFieldFromUnderAMessage() async throws {
        let gate = try await startLate(kept("m", "old", "Pecans"), kept("n", "other", "Walnuts"))
        field.type("see you at fi")
        gate.open()
        try await waitUntil("read") { !edit.kept.isEmpty }
        field.type("ve")
        shows("see you at five", edit: false)
        XCTAssertTrue(isMarked())
        XCTAssertEqual(account.lostTexts(), [.drafts])
        try await written()
        has("Pecans")
        field.send()
        try await waitUntil("sent") { room.texts.count == 1 }
        XCTAssertTrue(room.texts == ["see you at five"])
        XCTAssertEqual(edits.saves.count, 0, "the end of a message is saved into another one")
        try room.settle(try XCTUnwrap(room.ids.last))
        try await waitUntil("settled") { composer.state == .ready }
        XCTAssertTrue(isMarked(), "the edit waits still")
        XCTAssertEqual(account.lostTexts(), [.drafts])
        XCTAssertFalse(edit.isOpen)
        leaveRoom()
        try await enter()
        shows("Pecans", edit: true)
        XCTAssertEqual(edit.begun, 0)
        // From here on the next one follows as ever.
        try await save()
        shows("Walnuts", edit: true)
    }

    func testItOpensByTheChoiceOfItsMessage() async throws {
        let gate = try await startLate(kept("m", "first", "Pecans"))
        field.type("Walnuts")
        // Whatever was typed before counts, also when nothing is left of it.
        for _ in "Walnuts" { field.deleteLast() }
        gate.open()
        try await waitUntil("read") { isMarked() }
        shows("", edit: false)
        // Another one goes by, and it waits still.
        try await begin("n")
        model.endEdit()
        shows("", edit: false)
        model.edit("m")
        shows("Pecans", edit: true)
        XCTAssertEqual(edit.begun, 2)
        XCTAssertEqual(room.count("source m"), 0, "the core would take the text of now for its beginning")
        try await save()
        XCTAssertTrue(edits.saves.last?.base == "first")
        shows("", edit: false)
        XCTAssertFalse(isMarked())
    }

    /// Nobody types: it is there as if it had been read in time.
    func testItTakesAFieldThatNobodyHasTypedIn() async throws {
        let gate = try await startLate(kept("m", "old", "Pecans"))
        gate.open()
        try await waitUntil("read") { isMarked() }
        shows("Pecans", edit: true)
        field.tap()
        XCTAssertFalse(edit.isSaving, "a tap that was meant for something else")
    }

    func testASourceThatComesAfterTheFileTakesNothing() async throws {
        let file = try await startLate(kept("m", "old", "Pecans"))
        let gate = Gate()
        edits.onSource { _ in
            await gate.pass()
            return "other"
        }
        model.edit("n")
        try await waitUntil("asked") { room.count("source n") == 1 }
        file.open()
        try await waitUntil("read") { edit.isOpen }
        gate.open()
        try await waitUntil("the question") { edit.question != nil }
        shows("Pecans", edit: true)
        XCTAssertEqual(edit.message, "m")
    }

    // Those that wait

    func testTheChosenOneOfTwoThatWait() async throws {
        try await begins(kept("m", "old", "Pecans"), kept("n", "other", "Walnuts"), kept("q", "x", "Almonds"))
        shows("Pecans", edit: true)
        model.edit("q")
        shows("Pecans", edit: true)
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        shows("Almonds", edit: true)
        XCTAssertTrue(edit.kept.map(\.message) == ["q", "n"])
    }

    func testAnEditThatWaitsIsThereOnceHoweverOftenItComesBack() async throws {
        try await begins(kept("m", "old", "Pecans"), kept("n", "other", "Walnuts"))
        edit.restore([kept("n", "other", "Walnuts")])
        XCTAssertEqual(edit.kept.map(\.message), ["m", "n"])
    }

    func testADeletionTakesTheEditThatWaitsAlong() async throws {
        try await begins(kept("m", "old", "Pecans"), kept("n", "other", "Walnuts"))
        XCTAssertTrue(model.change("n", .delete))
        try await answered()
        shows("Pecans", edit: true)
        try await written()
        has("Walnuts", false)
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question).id, yes: true)
        XCTAssertFalse(edit.isOpen, "an edit of a message that the person has deleted")
    }

    /// The yes is for the text of when the question was asked, and for what waited then.
    func testTheAnswerToTheDeletionIsOfTheTextThatWasSeen() async throws {
        let gate = try await startLate(kept("m", "old", "Pecans"))
        try await begin()
        change(" ")
        saveEdit()
        let question = try XCTUnwrap(edit.question)
        gate.open()
        try await waitUntil("read") { edit.text.contains("Pecans") }
        model.answer(question.id, yes: true)
        try await answered()
        XCTAssertEqual(room.count("delete m"), 1)
        XCTAssertTrue(edit.isOpen && edit.text.contains("Pecans"), "a text from before went with the answer")
    }

    /// The same for the question of the menu.
    func testTheMenusDeletionIsOfTheTextThatWasSeenToo() async throws {
        for isLate in [false, true] {
            let edits = kept("m", "old", "Pecans")
            let gate = try await startLate(edits)
            if !isLate {
                gate.open()
                try await waitUntil("read") { edit.isOpen }
            }
            model.askDelete("m")
            let number = try XCTUnwrap(model.over?.number)
            gate.open()
            try await waitUntil("read after the question") { edit.isOpen }
            model.confirmDelete(number)
            try await answered()
            XCTAssertEqual(edit.isOpen, isLate, "late \(isLate)")
        }
    }

    func testAnEditThatIsReadAfterTheDeletionWasAskedForStays() async throws {
        let file = try await startLate(kept("m", "old", "Pecans"))
        let gate = Gate()
        room.onChange { _ in await gate.pass() }
        XCTAssertTrue(model.change("m", .delete))
        file.open()
        try await waitUntil("read") { edit.isOpen }
        gate.open()
        try await answered()
        shows("Pecans", edit: true)
    }

    // The bar

    func testTheBarOfAnEditFromBeforeShowsTheMessageAndNotTheNewText() async throws {
        try await begins(kept("m", "old", "Pecans"))
        XCTAssertTrue(edit.excerpt == "old")
    }

    // Above the first page

    private let old = Records.message("old1", at: 5, body: RowRecords.plain("old"), mine: true)

    func testAnEditOfAMessageAboveTheFirstPageIsSavedOnceItIsLoaded() async throws {
        for atMs in [5, nil] as [Int64?] {
            try await begins(kept("old1", "old", "Pecans", atMs: atMs))
            try await publish([next], from: 20)
            let gate = Gate()
            let version = room.snapshot().version
            room.onOlder(
                [
                    Records.timeline([own, next], more: true, version: version + 1, from: 10),
                    Records.timeline([old, own, next], more: true, version: version + 2, from: 5),
                ], at: gate)
            let before = room.count("older")
            field.send()
            XCTAssertTrue(edit.isSaving)
            XCTAssertEqual(edits.saves.count, 0)
            // Meanwhile it goes on.
            field.type("!")
            gate.open()
            try await saves(1)
            try await answered()
            XCTAssertEqual(room.count("older") - before, 2)
            XCTAssertEqual(edits.saves, [.init(message: "old1", text: "Pecans", base: "old")])
            shows("Pecans!", edit: true)
            XCTAssertNil(edit.error)
            field.ends()
        }
    }

    func testWhyAnEditIsNotSavedWhoseMessageIsNotFound() async throws {
        try await begins(kept("old1", "old", "Pecans", atMs: 5))
        try await publish([next], from: 20)
        room.onOlder { throw FfiError.NotConnected }
        field.send()
        try await waitUntil("said") { edit.failures == 1 }
        XCTAssertEqual(error(), Texts.english.resolve(L10n.room_timeline_jump_not_loaded))
        XCTAssertFalse(edit.isSaving)
        XCTAssertEqual(edits.saves.count, 0)
        shows("Pecans", edit: true)
        XCTAssertNil(told())
        // The whole room is loaded, and it is not there.
        edits.fail(FfiError.Refused(refusal: .messageGone))
        let gate = Gate()
        gate.open()
        room.onOlder([Records.timeline([own, next], version: room.snapshot().version + 1)], at: gate)
        try await save()
        XCTAssertEqual(error(), Texts.english.resolve(L10n.mobile_refusal_message_gone))
        shows("Pecans", edit: true)
    }

    /// Left while the pages come, it was not saved, and that is told; one that was given up asks for nothing more.
    func testASaveThatWaitsForThePagesEndsWithThePageAndWithTheEdit() async throws {
        for isLeft in [true, false] {
            try await begins(kept("old1", "old", "Pecans", atMs: 5))
            try await publish([next], from: 20)
            let gate = Gate()
            room.onOlder([Records.timeline([old, next], more: true, version: 9000, from: 5)], at: gate)
            field.send()
            try await waitUntil("asked") { room.count("older") > 0 }
            if isLeft {
                leaveRoom()
                let sentence = try await toldSoon()
                XCTAssertTrue(sentence.hasPrefix("Lounge (Server a): Edit: "))
                gate.open()
            } else {
                model.endEdit()
                model.answer(try XCTUnwrap(edit.question).id, yes: true)
                gate.open()
                try await waitUntil("the page") { model.newest?.rows.count == 2 }
            }
            try await quietWindow(0.05)
            XCTAssertEqual(edits.saves.count, 0)
            XCTAssertNil(told())
            if !isLeft { leaveRoom() }
            try await enter()
            shows(isLeft ? "Pecans" : "", edit: isLeft)
            field.ends()
        }
        _ = log.taken()
    }
}
