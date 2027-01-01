import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The edit of a message on a room's page: its bar, its button, its question, and where the person is after each. No
/// failure names a text.
final class RoomEditTests: RoomReadingTestCase {
    private var page: WritingController { stage.page! }
    private var field: MessageField { page.field }
    private var value: ComposerValue { page.composer.value }
    private var model: RoomModel { stage.model! }
    private var edit: MessageEdit { model.writing.edit }
    private var composer: ComposerModel { model.writing.composer }
    private var acts: TimelineActs { controller.drawing.acts }
    private var over: [UIViewController] { stage.window.rootViewController?.presentedOver ?? [] }
    private var alert: UIAlertController? { over.lazy.compactMap { $0 as? UIAlertController }.first }

    private var gates: [Gate] = []
    /// What VoiceOver was sent to, and what it was told.
    private var heard: [UIView] = []
    private var said: [String] = []

    override func tearDown() async throws {
        for gate in gates { gate.open() }
        Say.told = nil
        stage?.page?.field.resignFirstResponder()
        try await super.tearDown()
    }

    private func label(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func hold(_ error: (any Error)? = nil) -> Gate {
        gates.append(room.edits.hold(error))
        return gates[gates.count - 1]
    }

    /// `more`: behind the others.
    private func begin(
        _ size: UIContentSizeCategory = .large, _ more: MessageRow..., clock: ModelClock = .system
    ) async throws {
        try await open(Records.timeline(rows(0..<30) + more), size, clock: clock)
        room.onActions { _ in [.react, .edit, .quote, .copyLink, .pin, .delete] }
        field.keyboardType = .asciiCapable
        Say.heard = { [unowned self] in
            heard.append($0)
            if $0 === stage.page?.field, !over.isEmpty { XCTFail("sent to the field under something else") }
        }
        Say.said = { [unowned self] in said.append(label($0)) }
        Say.told = { [unowned self] in said.append($0) }
    }

    /// The choice in the menu, until the person can type.
    private func choose(_ id: String = "29", line: UInt = #line) async throws {
        acts.choose(.edit, id, atMs: Int64(id)! * 1000)
        try await waitUntil("the bar", line: line) { self.value.edit?.id == "m:\(id)" }
        try await waitUntil("the keyboard", line: line) { self.isKeyboardUp && !self.page.isFieldAwaited }
    }

    private var isKeyboardUp: Bool {
        field.isFirstResponder
            && page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
            && !page.isUnderWay
    }

    private func tapSave() { page.sendButton.sendActions(for: .primaryActionTriggered) }

    private func tapSaveOnceItIsOn(line: UInt = #line) async throws {
        try await waitUntil("the button is on", line: line) { self.page.sendButton.isEnabled }
        tapSave()
    }

    private func tapCancel() throws {
        try XCTUnwrap(page.composer.line.bars.first).button.sendActions(for: .primaryActionTriggered)
    }

    private func settle(_ time: Int = 250) async throws { try await Task.sleep(for: .milliseconds(time)) }

    private func question(line: UInt = #line) async throws -> UIAlertController {
        try await waitUntil("the question", line: line) {
            self.alert.map { $0.view.window != nil && !$0.isBeingPresented } ?? false
        }
        return try XCTUnwrap(alert)
    }

    /// As the finger does it.
    private func press(_ action: UIAlertAction?) throws {
        let action = try XCTUnwrap(action)
        typealias Handler = @convention(block) (UIAlertAction) -> Void
        let handler = try XCTUnwrap(action.value(forKey: "handler")) as AnyObject
        unsafeBitCast(handler, to: Handler.self)(action)
    }

    /// Until the question has gone.
    private func answer(_ yes: Bool) async throws {
        let alert = try await question()
        if yes {
            try await waitUntil("the yes works") { alert.actions.last?.isEnabled == true }
            try press(alert.actions.last)
        } else {
            alert.dismiss(animated: true)
        }
        try await waitUntil("the question has gone") { self.over.isEmpty }
        try await settle()
    }

    // How it begins and ends

    func testAnEditTakesTheFieldAndTheBarsAndGivesThemBack() async throws {
        try await begin()
        field.insertText("a draft")
        for id in ["28", "27"] { XCTAssertEqual(model.quote(id), .added) }
        try await waitUntil("the quotes") { self.value.quotes.count == 2 }
        try await choose()
        XCTAssertTrue(field.text == "old")
        XCTAssertEqual(field.selectedRange, NSRange(location: 3, length: 0), "the cursor")
        XCTAssertEqual(page.composer.line.bars.count, 1)
        XCTAssertNil(part("composer.quote.1"))
        XCTAssertNotNil(part("edit.cancel"))
        let words = try XCTUnwrap(part("edit.words")).label
        XCTAssertTrue(words.hasPrefix(label(L10n.room_composer_editing)) && words.hasSuffix("old"))
        XCTAssertEqual(field.accessibilityLabel, label(L10n.room_composer_editing))
        XCTAssertEqual(page.sendButton.accessibilityIdentifier, "composer.send")
        XCTAssertEqual(page.sendButton.accessibilityLabel, label(L10n.room_composer_save))
        XCTAssertTrue(heard.last === field, "the ear goes to the field")
        // Unchanged: at once. Its bar has taken the place of the quotes'.
        let cross = page.composer.line.bars.first?.button
        Say.standing = { cross }
        page.composer.line.now = { .now + QuestionGate.delay }
        try tapCancel()
        try await waitUntil("the draft") { self.value.edit == nil && self.value.quotes.count == 2 }
        XCTAssertTrue(field.text == "a draft")
        XCTAssertNotNil(part("composer.quote.2"))
        XCTAssertNil(part("edit.words"))
        XCTAssertNotEqual(field.accessibilityLabel, label(L10n.room_composer_editing))
        XCTAssertEqual(page.sendButton.accessibilityLabel, label(L10n.room_composer_send))
        try await settle()
        XCTAssertTrue(heard.last === controller.cell("m:29"), "back at the row")
        XCTAssertEqual(over.count, 0)
    }

    /// Reading older messages, whose place is kept through the bar's coming and going.
    func testTheListKeepsItsPlace() async throws {
        try await begin()
        try await stage.openKeyboard()
        list.contentOffset.y = list.contentSize.height / 3
        try await rest()
        let before = try stage.now()
        let line = try XCTUnwrap(before.lines.filter { before.free.contains($0.value.lowerBound) }.keys.min())
        let top = try XCTUnwrap(before.lines[line]).lowerBound
        try await choose()
        try await rest()
        XCTAssertEqual(try XCTUnwrap(try stage.now().lines[line]).lowerBound, top, accuracy: 1)
        try tapCancel()
        try await waitUntil("the end") { self.value.edit == nil }
        try await rest()
        XCTAssertEqual(try XCTUnwrap(try stage.now().lines[line]).lowerBound, top, accuracy: 1)
    }

    func testEditInTheSheetOpensTheKeyboardOnceTheSheetHasGone() async throws {
        try await begin()
        acts.more("29", 29_000, nil)
        func entry() -> Ear.Element? { over.last.flatMap { Ear.element("menu.edit", in: $0.view) } }
        try await waitUntil("the entry") { entry() != nil }
        entry()?.activate()
        try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited }
        XCTAssertTrue(over.isEmpty)
        XCTAssertTrue(field.text == "old")
        try await settle(600)
        XCTAssertTrue(field.isFirstResponder)
        XCTAssertTrue(heard.last === field, "the ear is at the field, not back at the row")
    }

    /// By VoiceOver's own action on the row: no menu goes, and nothing else on the page changes.
    func testEditChosenAgainOpensTheKeyboardAgain() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        page.hideButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("no keyboard") { !self.field.isFirstResponder && !self.page.isUnderWay }
        // Nothing of the first choice draws the page any more.
        try await settle(1500)
        XCTAssertFalse(field.isFirstResponder)
        heard = []
        try await choose()
        XCTAssertTrue(heard.last === field, "the ear goes to the field")
        XCTAssertTrue(field.text == "older", "what was typed stays")
    }

    /// The edit ends by itself, and the draft's quote has its button where that of the edit was.
    func testATapMeantForTheEditTakesNoQuote() async throws {
        try await begin()
        field.insertText("a draft")
        XCTAssertEqual(model.quote("28"), .added)
        try await waitUntil("the quote") { self.value.quotes.count == 1 }
        var now = ContinuousClock.now
        page.composer.line.now = { now }
        try await choose()
        field.insertText("er")
        let gate = hold()
        now += QuestionGate.delay
        try await tapSaveOnceItIsOn()
        try await waitUntil("asked") { self.room.edits.saves.count == 1 }
        gate.open()
        try await waitUntil("the draft") { self.value.edit == nil }
        now += QuestionGate.delay - .milliseconds(1)
        try tapCancel()
        XCTAssertEqual(composer.quotes.count, 1, "the draft's quote")
        now += .milliseconds(1)
        try tapCancel()
        XCTAssertEqual(composer.quotes.count, 0)
    }

    /// One that ends at once, and one that asks first.
    func testASecondTapOnTheCrossOfTheEditDoesNothing() async throws {
        try await begin()
        field.insertText("a draft")
        XCTAssertEqual(model.quote("28"), .added)
        try await waitUntil("the quote") { self.value.quotes.count == 1 }
        var now = ContinuousClock.now
        page.composer.line.now = { now }
        try await choose()
        now += QuestionGate.delay
        try tapCancel()
        try await waitUntil("the draft") { self.value.edit == nil }
        now += QuestionGate.delay - .milliseconds(1)
        try tapCancel()
        XCTAssertEqual(composer.quotes.count, 1, "the draft's quote")

        try await choose()
        field.insertText("er")
        now += QuestionGate.delay
        try tapCancel()
        let first = try XCTUnwrap(edit.question?.id)
        now += QuestionGate.delay - .milliseconds(1)
        try tapCancel()
        XCTAssertEqual(edit.question?.id, first, "asked once")
        try await answer(false)
        XCTAssertTrue(edit.isOpen)
    }

    private func discard() throws {
        let actions = try XCTUnwrap(part("row.30")).own
        try XCTUnwrap(actions.first { $0.name == label(L10n.room_timeline_discard) }).act()
    }

    /// The bar moves the lines: "Discard" may come under a finger that was meant for something else.
    func testDiscardRestsWhenTheBarOfTheEditComesAndGoes() async throws {
        let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        try await begin(
            .large, Records.message("30", at: 30_000, body: RowRecords.plain("words"), mine: true, delivery: failure))
        var now = ContinuousClock.now
        acts.now = { now }
        func rests(_ what: String, line: UInt = #line) throws {
            try discard()
            now += QuestionGate.delay - .milliseconds(1)
            try discard()
            XCTAssertEqual(room.count("discard 30"), 0, what, line: line)
            now += .milliseconds(1)
        }
        try await choose()
        try rests("the bar has come")
        try tapCancel()
        try rests("the tap on the cross")
        try await waitUntil("the end") { self.value.edit == nil }
        try rests("the bar has gone")

        try await choose()
        field.insertText("er")
        let gate = hold()
        try await tapSaveOnceItIsOn()
        try await waitUntil("asked") { self.room.edits.saves.count == 1 }
        now += QuestionGate.delay
        gate.open()
        try await waitUntil("saved") { self.value.edit == nil }
        try rests("the bar has gone by itself")
        try discard()
        XCTAssertEqual(room.count("discard 30"), 1)
    }

    // The keyboard that is waited for

    /// Something lies over the page for long.
    func testAKeyboardThatWasHiddenDoesNotComeAgain() async throws {
        try await begin()
        try await stage.openKeyboard()
        page.isFree = { false }
        acts.choose(.edit, "29", atMs: 29_000)
        try await waitUntil("the field is awaited") { self.value.edit != nil && self.page.isFieldAwaited }
        page.hideButton.sendActions(for: .primaryActionTriggered)
        XCTAssertFalse(page.isFieldAwaited)
        page.isFree = { true }
        try await settle(700)
        XCTAssertFalse(field.isFirstResponder)
        XCTAssertTrue(edit.isOpen)
    }

    func testAnEditThatHasEndedOpensNoKeyboardForTheDraft() async throws {
        try await begin()
        page.isFree = { false }
        acts.choose(.edit, "29", atMs: 29_000)
        try await waitUntil("the field is awaited") { self.value.edit != nil && self.page.isFieldAwaited }
        try tapCancel()
        try await waitUntil("the end") { self.value.edit == nil }
        XCTAssertFalse(page.isFieldAwaited)
        page.isFree = { true }
        try await settle(700)
        XCTAssertFalse(field.isFirstResponder)
    }

    /// The system takes the keyboard away once more while its menu ends.
    func testTheFieldIsAwaitedUntilTheMenuHasEnded() async throws {
        try await begin()
        let menu = try XCTUnwrap(try MadeMenu(controller, on: "m:29"))
        try await menu.open(over: page)
        acts.choose(.edit, "29", atMs: 29_000)
        try await waitUntil("the bar") { self.value.edit != nil }
        XCTAssertFalse(field.isFirstResponder, "under the menu")
        try await menu.fades()
        try await waitUntil("the keyboard") { self.field.isFirstResponder }
        XCTAssertTrue(page.isFieldAwaited, "the menu has not ended")
        field.resignFirstResponder()
        try await waitUntil("the keyboard again") { self.field.isFirstResponder }
        menu.ends()
        try await waitUntil("the end of the wait") { !self.page.isFieldAwaited }
        XCTAssertTrue(field.isFirstResponder)
        XCTAssertEqual(heard.count { $0 === field }, 1)
    }

    func testAnEditFromTheDiskAsksForNoKeyboard() async throws {
        try await begin()
        edit.restore([KeptTexts.Edit(message: "29", base: "old", text: "new", atMs: 29_000)])
        try await waitUntil("the bar") { self.value.edit != nil }
        XCTAssertTrue(field.text == "new")
        try await settle(600)
        XCTAssertFalse(field.isFirstResponder || page.isFieldAwaited)
    }

    // "Save"

    func testSaveWaitsOnceAndEndsTheEdit() async throws {
        let clock = ManualClock()
        try await begin(clock: clock.model)
        field.insertText("a draft")
        try await choose()
        let gate = hold()
        field.insertText("er")
        XCTAssertFalse(page.sendButton.isEnabled, "it rests under the finger that has chosen")
        clock.advance(by: QuestionGate.delay)
        try await tapSaveOnceItIsOn()
        XCTAssertTrue(field.text == "older", "nothing flashes")
        try await waitUntil("it waits") { self.value.send == .waits }
        XCTAssertEqual(page.sendButton.accessibilityValue, label(L10n.mobile_settings_saving))
        XCTAssertFalse(page.sendButton.isEnabled)
        tapSave()
        field.send()
        try await settle()
        XCTAssertEqual(room.edits.saves, [.init(message: "29", text: "older", base: "old")])
        gate.open()
        try await waitUntil("the draft") { self.value.edit == nil }
        XCTAssertTrue(field.text == "a draft")
        try await waitUntil("said") { self.said.contains(self.label(L10n.account_saved)) }
        XCTAssertEqual(said.count { $0 == label(L10n.account_saved) }, 1)
    }

    /// The model has gone on, and the page is not drawn anew yet. That the button rests does not help: the test's clock
    /// is past it.
    func testATapCountsForTheButtonThatWasDrawn() async throws {
        let clock = ManualClock()
        try await begin(clock: clock.model)
        func isOn(line: UInt = #line) async throws {
            clock.advance(by: QuestionGate.delay)
            try await waitUntil("the button is on", line: line) { self.page.sendButton.isEnabled }
        }
        /// The edit ends, with what is changed.
        func end() throws {
            model.endEdit()
            model.answer(try XCTUnwrap(edit.question).id, yes: true)
            clock.advance(by: QuestionGate.delay)
        }
        field.insertText("a draft")
        // Both wait, for something was typed.
        edit.restore([
            KeptTexts.Edit(message: "29", base: "old", text: "new", atMs: 29_000),
            KeptTexts.Edit(message: "28", base: "old", text: " ", atMs: 28_000),
        ])
        try await isOn()
        edit.begin("29", atMs: 29_000)
        clock.advance(by: QuestionGate.delay)
        XCTAssertNil(value.edit, "drawn for the draft")
        tapSave()
        XCTAssertFalse(edit.isSaving)
        XCTAssertTrue(edit.isOpen && field.text == "new")

        try await waitUntil("the bar") { self.value.edit != nil }
        try await isOn()
        try end()
        XCTAssertNotNil(value.edit, "drawn for the edit")
        tapSave()
        XCTAssertEqual(composer.state, .ready)
        XCTAssertTrue(field.text == "a draft" && composer.text == "a draft")

        try await waitUntil("the draft") { self.value.edit == nil }
        try await choose()
        while !field.text.isEmpty { field.deleteBackward() }
        try await isOn()
        try end()
        edit.begin("28", atMs: 28_000)
        clock.advance(by: QuestionGate.delay)
        XCTAssertEqual(value.edit?.id, "m:29", "drawn for the other one")
        tapSave()
        XCTAssertTrue(edit.message == "28")
        XCTAssertNil(edit.question)
        try await settle()
        XCTAssertEqual(room.edits.saves.count + room.texts.count, 0)
    }

    func testVoiceOverGoesFromTheBarToTheMessageThatIsSaved() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        let gate = hold()
        try await tapSaveOnceItIsOn()
        try await waitUntil("asked") { self.room.edits.saves.count == 1 }
        let words = page.composer.line.bars.first?.words
        Say.standing = { words }
        gate.open()
        try await waitUntil("back at the row") { self.heard.last.map { $0 === self.controller.cell("m:29") } ?? false }
        XCTAssertNil(value.edit)
    }

    func testTheEndOfASaveSendsVoiceOverNowhereUnderASheet() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        let gate = hold()
        try await tapSaveOnceItIsOn()
        try await waitUntil("asked") { self.room.edits.saves.count == 1 }
        let words = page.composer.line.bars.first?.words
        Say.standing = { words }
        acts.more("28", 28_000, nil)
        try await waitUntil("the sheet") { self.over.count == 1 && !self.over[0].isBeingPresented }
        heard = []
        gate.open()
        try await waitUntil("saved") { self.value.edit == nil }
        XCTAssertEqual(heard.count, 0)
        model.closeOver(try XCTUnwrap(model.over).number)
        try await waitUntil("at the message of the sheet") { !self.heard.isEmpty }
        XCTAssertTrue(over.isEmpty && heard.count == 1 && heard[0] === controller.cell("m:28"))
    }

    /// The text stays, with the cursor in it and what can be undone, and a key goes on.
    func testAfterSaveTheFieldIsAsItWas() async throws {
        try await begin()
        try await choose()
        field.insertText(" one two")
        field.selectedRange = NSRange(location: 4, length: 0)
        let height = field.bounds.height
        let gate = hold(FfiError.NotConnected)
        try await tapSaveOnceItIsOn()
        XCTAssertEqual(field.selectedRange, NSRange(location: 4, length: 0))
        XCTAssertEqual(field.bounds.height, height)
        XCTAssertEqual(field.undoManager?.canUndo, true)
        field.insertText("x")
        XCTAssertTrue(field.text == "old xone two")
        gate.open()
        try await waitUntil("the reason") { self.edit.error != nil }
        XCTAssertTrue(field.text == "old xone two")
        XCTAssertEqual(field.selectedRange, NSRange(location: 5, length: 0))
        XCTAssertEqual(room.edits.saves.count, 1)
        XCTAssertTrue(room.edits.saves.first?.text == "old one two")
    }

    /// Japanese and Chinese: the word that is being composed is saved with the rest, and stands there once.
    func testSaveTakesAWordThatIsBeingComposed() async throws {
        try await begin()
        try await choose()
        field.insertText(" ")
        field.setMarkedText("にほんご", selectedRange: NSRange(location: 4, length: 0))
        let gate = hold(FfiError.NotConnected)
        try await waitUntil("the button is on") { self.page.sendButton.isEnabled }
        XCTAssertNotNil(field.markedTextRange)
        tapSave()
        XCTAssertTrue(field.text == "old にほんご")
        XCTAssertNil(field.markedTextRange)
        XCTAssertEqual(field.selectedRange, NSRange(location: 8, length: 0))
        try await waitUntil("asked") { self.room.edits.saves.count == 1 }
        XCTAssertTrue(room.edits.saves[0].text == "old にほんご")
        field.setMarkedText("か", selectedRange: NSRange(location: 1, length: 0))
        gate.open()
        try await waitUntil("the reason") { self.edit.error != nil }
        XCTAssertNotNil(field.markedTextRange, "the answer ends no word")
        XCTAssertTrue(field.text == "old にほんごか")
    }

    // The question

    func testABlankTextAsksBeforeTheMessageIsDeleted() async throws {
        try await begin()
        field.insertText("a draft")
        try await choose()
        while !field.text.isEmpty { field.deleteBackward() }
        try await waitUntil("the button is on") { self.page.sendButton.isEnabled }
        _ = stopRests()
        tapSave()
        let first = try await question()
        XCTAssertEqual(first.title, label(try XCTUnwrap(edit.question).title))
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertFalse(first.actions.last?.isEnabled ?? true, "at once it is off")
        RestClock.goOn()
        try await waitUntil("the list is covered") { self.asked.last == "hidden" }
        heard = []
        try await answer(false)
        XCTAssertTrue(edit.isOpen)
        XCTAssertNil(edit.question)
        XCTAssertTrue(heard.last === page.composer.line.bars.first?.words, "the ear is at the edit")
        // The key does what the button does.
        try await waitUntil("on again") { self.page.sendButton.isEnabled }
        field.send()
        let left = rows(0..<29)
        room.onChange { [room] call in
            if call.hasPrefix("delete") { try room?.publish(Records.timeline(left, version: 60)) }
        }
        heard = []
        try await answer(true)
        try await waitUntil("the message has gone") { self.controller.cell("m:29") == nil }
        XCTAssertEqual(room.calls.count { $0.hasPrefix("delete") }, 1)
        XCTAssertEqual(room.edits.saves.count, 0)
        try await waitUntil("the draft") { self.value.edit == nil }
        XCTAssertTrue(field.text == "a draft")
        try await waitUntil("the neighbour") { self.heard.last.map { $0 === self.controller.cell("m:28") } ?? false }
    }

    /// The question has long gone, and VoiceOver was sent to the edit's bar, as the message goes and the edit with it.
    func testVoiceOverGoesToTheNeighbourAfterALateDeletionToo() async throws {
        try await begin()
        try await choose()
        while !field.text.isEmpty { field.deleteBackward() }
        let (gate, end) = (Gate(), Gate())
        gates += [gate, end]
        let room = room!
        room.onChange { call in
            guard call.hasPrefix("delete") else { return }
            await gate.pass()
            try room.publish(room.snapshot().with(rows: Array(room.snapshot().rows.dropLast())))
            await end.pass()
        }
        try await tapSaveOnceItIsOn()
        Say.standing = { [unowned self] in heard.last }
        try await answer(true)
        try await settle(1500)
        gate.open()
        // The row first: the other way round VoiceOver would be at it again.
        try await waitUntil("the message has gone") { self.controller.cell("m:29") == nil }
        XCTAssertNotNil(value.edit)
        end.open()
        try await waitUntil("the end") { self.value.edit == nil }
        try await settle(500)
        XCTAssertTrue(heard.last === controller.cell("m:28"), "the neighbour")
    }

    func testAChangedEditAsksBeforeItEnds() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        try tapCancel()
        let alert = try await question()
        XCTAssertEqual(alert.title, label(try XCTUnwrap(edit.question).title))
        try await answer(false)
        XCTAssertTrue(edit.isOpen && field.text == "older")
        XCTAssertTrue(heard.last === page.composer.line.bars.first?.words)
        try await settle(700)
        try tapCancel()
        try await answer(true)
        try await waitUntil("the end") { self.value.edit == nil }
        XCTAssertTrue(field.text.isEmpty)
        XCTAssertTrue(heard.last === controller.cell("m:29"))
    }

    func testAnotherEditIsAskedForAndTakesTheField() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        acts.choose(.edit, "28", atMs: 28_000)
        try await answer(true)
        try await waitUntil("the other one") { self.value.edit?.id == "m:28" }
        try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited }
        XCTAssertTrue(field.text == "old")
        XCTAssertTrue(heard.last === field)
    }

    func testTheQuestionGoesWithTheEditAndItsRoomAndUnderAnotherPage() async throws {
        let ends: [(String, () throws -> Void)] = [
            ("the edit is saved", { self.gates.last?.open() }),
            ("left", { self.stage.app.setPath([], for: "a") }),
            ("the room is gone", { try self.room.end(.gone) }),
            (
                "another page",
                { self.stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .account]) }
            ),
        ]
        for (what, end) in ends {
            try await begin()
            try await choose()
            field.insertText("er")
            _ = hold()
            try await tapSaveOnceItIsOn()
            try await waitUntil("asked") { self.room.edits.saves.count == 1 }
            field.insertText("s")
            field.deleteBackward()
            model.endEdit()
            _ = try await question()
            try end()
            try await waitUntil("\(what): no question") { self.over.isEmpty }
            for gate in gates { gate.open() }
            gates = []
            try await stage.close()
            stage = nil
        }
    }

    /// The question first, then the quote, whose field has the keyboard.
    func testAQuoteOverAnEditOpensTheKeyboard() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        page.hideButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("no keyboard") { !self.field.isFirstResponder }
        acts.quote("28", 28_000)
        try await answer(true)
        try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited }
        XCTAssertEqual(value.quotes.map(\.id), ["28"])
        XCTAssertNil(value.edit)
        XCTAssertTrue(heard.last === field)
    }

    /// What is there first stays, and the question comes after it.
    func testNeverTwoThingsAtATime() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        acts.more("28", 28_000, nil)
        try await waitUntil("the sheet") { self.over.count == 1 && !self.over[0].isBeingPresented }
        model.endEdit()
        try await settle(500)
        XCTAssertEqual(over.count, 1)
        XCTAssertNil(alert)
        model.closeOver(try XCTUnwrap(model.over).number)
        _ = try await question()
        XCTAssertEqual(over.count, 1)
    }

    /// The person has emptied the field meanwhile: that question is another one.
    func testAYesIsForTheQuestionThatWasRead() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        try tapCancel()
        let first = try await question()
        try await waitUntil("the yes works") { first.actions.last?.isEnabled == true }
        while !field.text.isEmpty { field.deleteBackward() }
        edit.save()
        XCTAssertEqual(edit.question?.kind, .delete)
        try press(first.actions.last)
        XCTAssertEqual(edit.question?.kind, .delete)
        try await waitUntil("the other one") { self.alert.map { $0 !== first } ?? false }
        XCTAssertEqual(alert?.title, label(try XCTUnwrap(edit.question).title))
        try await answer(false)
        XCTAssertTrue(edit.isOpen)
        XCTAssertEqual(room.calls.count { $0.hasPrefix("delete") }, 0)
    }

    func testAQuestionWhereThereIsNoList() async throws {
        stage = try await RoomStage()
        room = try await stage.open(Records.timeline([]))
        edit.restore([KeptTexts.Edit(message: "29", base: "old", text: "new", atMs: 29_000)])
        try await waitUntil("the bar") { self.value.edit != nil }
        XCTAssertNil(stage.controller)
        try tapCancel()
        try await answer(false)
        XCTAssertTrue(edit.isOpen)
        try await settle(700)
        try tapCancel()
        try await answer(true)
        try await waitUntil("the end") { self.value.edit == nil }
    }

    /// The text of the message comes when a sheet of another one is there.
    func testVoiceOverGoesFromASheetToTheFieldThatIsAwaited() async throws {
        try await begin()
        let gate = Gate()
        gates.append(gate)
        room.edits.onSource { _ in
            await gate.pass()
            return "old"
        }
        acts.choose(.edit, "29", atMs: 29_000)
        acts.more("28", 28_000, nil)
        try await waitUntil("the sheet") { self.over.count == 1 && !self.over[0].isBeingPresented }
        gate.open()
        try await waitUntil("the field is awaited") { self.value.edit != nil && self.page.isFieldAwaited }
        heard = []
        model.closeOver(try XCTUnwrap(model.over).number)
        try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited }
        XCTAssertTrue(heard.count == 1 && heard[0] === field)
    }

    // The line over the field

    func testAFailureStandsOverTheFieldAndIsSaidOnce() async throws {
        let clock = ManualClock()
        try await begin(clock: clock.model)
        try await choose()
        let errors: [(FfiError, LocalizedText?)] = [
            (.NotConnected, nil), (.Timeout, L10n.mobile_composer_edit_maybe_saved),
            (.Refused(refusal: .changedMeanwhile), L10n.mobile_composer_edit_changed),
        ]
        for (error, text) in errors {
            room.edits.fail(error)
            field.insertText("e")
            said = []
            let count = edit.failures
            clock.advance(by: QuestionGate.delay)
            try await tapSaveOnceItIsOn()
            try await waitUntil("the line") { self.edit.failures > count && self.value.line?.kind == .error }
            let shown = try XCTUnwrap(value.line?.text)
            if let text { XCTAssertEqual(shown, label(text)) }
            XCTAssertNotNil(part("composer.line"))
            XCTAssertNotNil(part("edit.words"))
            XCTAssertFalse(page.sendButton.isEnabled, "it rests")
            try await settle(500)
            XCTAssertEqual(said.count { $0 == shown }, 1)
        }
        clock.advance(by: QuestionGate.delay)
        try await tapSaveOnceItIsOn()
        try await waitUntil("asked") { self.room.edits.saves.count == 4 }
        XCTAssertNil(room.edits.saves[3].base, "it takes the place of whatever is there")
    }

    func testTheSameFailureTwiceIsTwo() async throws {
        try await begin()
        try await choose()
        field.insertText("er")
        room.edits.fail(FfiError.NotConnected)
        var lines: [ComposerValue.Line] = []
        said = []
        for count in 1...2 {
            try await tapSaveOnceItIsOn()
            try await waitUntil("line \(count)") { self.value.line?.kind == .error && self.value.line != lines.last }
            lines.append(try XCTUnwrap(value.line))
            try await waitUntil("said") { self.said.count { $0 == lines[0].text } == count }
        }
        XCTAssertTrue(lines[0].text == lines[1].text)
    }

    /// Under another page, and with the app in the background.
    func testAFailureThatNobodySeesIsSaidOnceThePageIsSeen() async throws {
        for isCovered in [false, true] {
            try await begin()
            try await choose()
            field.insertText("er")
            let gate = hold(FfiError.NotConnected)
            try await tapSaveOnceItIsOn()
            try await waitUntil("asked") { self.room.edits.saves.count == 1 }
            let (old, edit) = (page, edit)
            if isCovered {
                stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .account])
                try await waitUntil("covered") { old.view.window == nil }
            } else {
                stage.shown.phase = .background
                try await settle()
            }
            said = []
            gate.open()
            try await waitUntil("failed") { edit.error != nil }
            let text = label(try XCTUnwrap(edit.error))
            try await settle(500)
            XCTAssertEqual(said.count { $0 == text }, 0, "covered \(isCovered)")
            if isCovered { stage.app.setPath([.room(rid: "general")], for: "a") } else { stage.shown.phase = .active }
            try await waitUntil("said") { self.said.contains(text) }
            XCTAssertEqual(value.line?.text, text)
            try await settle(500)
            XCTAssertEqual(said.count { $0 == text }, 1, "covered \(isCovered)")
            try await stage.close()
            stage = nil
        }
    }

    /// A short message tells of it.
    func testWhyTheDraftCameBackIsNotSaidUnderAnEdit() async throws {
        try await begin()
        let gate = Gate()
        gates.append(gate)
        room.onSend { _ in
            await gate.pass()
            throw FfiError.NotConnected
        }
        field.insertText("a draft")
        try await tapSaveOnceItIsOn()
        try await waitUntil("it is on its way") { self.composer.state == .taking }
        try await choose()
        said = []
        gate.open()
        try await waitUntil("it is back") { self.composer.error != nil }
        try await waitUntil("the short message") { self.stage.app.messages.current != nil }
        try await settle(500)
        XCTAssertFalse(said.contains(label(try XCTUnwrap(composer.error))))
        XCTAssertNil(value.line)
    }

    /// An edit from an earlier process, whose sentence nobody has read.
    func testWhatARestoredEditReplacesIsSaid() async throws {
        try await begin()
        edit.restore([KeptTexts.Edit(message: "29", base: nil, text: "new", atMs: 29_000)])
        let text = label(L10n.mobile_composer_edit_changed)
        try await waitUntil("the line") { self.value.line?.text == text }
        try await waitUntil("said") { self.said.contains(text) }
        stage.app.setPath([], for: "a")
        try await waitUntil("left") { self.stage.page == nil }
        said = []
        room = try await stage.open(Records.timeline(rows(0..<30)))
        try await waitUntil("the line") { self.value.line?.text == text }
        try await waitUntil("said on the new page") { self.said.contains(text) }
        try await settle(500)
        XCTAssertEqual(said.count { $0 == text }, 1)
    }

    // The largest text

    func testTheBarIsWholeAtTheLargestText() async throws {
        try await begin(.accessibilityExtraExtraExtraLarge)
        room.edits.onSource { _ in String(repeating: "many words ", count: 6) }
        acts.choose(.edit, "29", atMs: 29_000)
        try await waitUntil("the bar") { self.value.edit != nil }
        page.leaveField()
        field.closeKeyboard()
        try await settle(600)
        let bar = try XCTUnwrap(page.composer.line.bars.first)
        let labels = bar.words.subviews.compactMap { $0 as? UILabel }
        XCTAssertEqual(labels.count, 2)
        for label in labels {
            let wanted = label.sizeThatFits(CGSize(width: label.bounds.width, height: 10_000)).height
            XCTAssertGreaterThanOrEqual(label.bounds.height + 0.5, wanted)
            XCTAssertEqual(label.numberOfLines, 0)
        }
    }

    /// Of a draft with quotes the area stood at its end.
    func testTheBarComesIntoSightAtTheLargestText() async throws {
        try await begin(.accessibilityExtraExtraExtraLarge)
        room.edits.onSource { _ in String(repeating: "many words ", count: 6) }
        for id in ["28", "27"] { XCTAssertEqual(model.quote(id), .added) }
        try await waitUntil("the quotes") { self.value.quotes.count == 2 }
        try await stage.openKeyboard()
        let line = page.composer.line
        line.contentOffset.y = line.contentSize.height - line.bounds.height
        line.layoutIfNeeded()
        XCTAssertGreaterThan(line.contentOffset.y, 0)
        try await choose()
        let bar = try XCTUnwrap(line.bars.first)
        XCTAssertGreaterThan(line.contentSize.height, line.bounds.height + 1, "it scrolls")
        XCTAssertEqual(line.contentOffset.y, bar.frame.minY, accuracy: 0.5)
    }

    // The page goes

    /// Drags the page back over these places. `text`: of the edit, which stands there all the way.
    private func drag(_ places: [CGFloat], _ text: String) async throws {
        let (old, y) = (page, stage.window.bounds.height / 4)
        var farthest: CGFloat = 0
        try await TestFinger.drag(places.map { CGPoint(x: $0, y: y) }, in: stage.window) {
            var next = old.view.superview
            while let view = next {
                farthest = max(farthest, view.layer.presentation()?.frame.minX ?? 0)
                next = view.superview
            }
            XCTAssertTrue(old.field.text == text, "the field while it slides")
            XCTAssertNotNil(old.composer.value.edit, "the bar while it slides")
        }
        XCTAssertGreaterThan(farthest, 80, "the page does not slide")
    }

    /// Back by the finger: first it is lifted near the edge again, and the page stays; then the page goes.
    func testADragLeavesNoTextOfTheEditInTheDraft() async throws {
        let out = Array(stride(from: CGFloat(40), through: 220, by: 6))
        for isChanged in [false, true] {
            try await begin()
            field.insertText("a draft")
            try await choose()
            if isChanged { field.insertText("er") }
            let text = isChanged ? "older" : "old"
            // Right after the keyboard has come the system slides no page now and then.
            try await settle(800)
            try await drag(out + out.reversed(), text)
            try await settle(800)
            // With its edit or without one, but never something in between.
            XCTAssertEqual(edit.isOpen, value.edit != nil)
            XCTAssertTrue(field.text == (edit.isOpen ? text : "a draft"))
            XCTAssertTrue(edit.isOpen || !isChanged)
            XCTAssertTrue(composer.text == "a draft")

            if edit.isOpen {
                try await drag(out + [280, 340], text)
                try await waitUntil("the page has gone") { self.stage.page == nil }
                room = try await stage.open(Records.timeline(rows(0..<30)))
                try await waitUntil("the text") { self.field.text == (isChanged ? text : "a draft") }
                XCTAssertEqual(value.edit != nil, isChanged)
                XCTAssertTrue(composer.text == "a draft")
            }
            try await stage.close()
            stage = nil
        }
    }

    /// Nothing flashes in the field or over it while the page goes.
    func testAnUnchangedEditStandsThereUntilThePageHasGone() async throws {
        try await begin()
        field.insertText("a draft")
        try await choose()
        let old = page
        stage.app.setPath([], for: "a")
        while old.view.window != nil {
            guard old.field.text == "old", old.composer.value.edit != nil else {
                return XCTFail("something else stands there")
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        room = try await stage.open(Records.timeline(rows(0..<30)))
        try await waitUntil("the draft") { self.field.text == "a draft" }
        XCTAssertNil(value.edit)
    }
}
