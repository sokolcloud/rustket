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

    private func begin(_ size: UIContentSizeCategory = .large) async throws {
        try await open(Records.timeline(rows(0..<30)), size)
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
        try await begin()
        field.insertText("a draft")
        try await choose()
        let gate = hold()
        field.insertText("er")
        XCTAssertFalse(page.sendButton.isEnabled, "it rests under the finger that has chosen")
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
        try await tapSaveOnceItIsOn()
        let first = try await question()
        XCTAssertEqual(first.title, label(try XCTUnwrap(edit.question).title))
        XCTAssertFalse(first.actions.last?.isEnabled ?? true, "at once it is off")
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
        let gate = Gate()
        gates.append(gate)
        let room = room!
        room.onChange { call in
            guard call.hasPrefix("delete") else { return }
            await gate.pass()
            try room.publish(room.snapshot().with(rows: Array(room.snapshot().rows.dropLast())))
        }
        try await tapSaveOnceItIsOn()
        Say.standing = { [unowned self] in heard.last }
        try await answer(true)
        try await settle(1500)
        gate.open()
        try await waitUntil("the end") { self.controller.cell("m:29") == nil && self.value.edit == nil }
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

    // The line over the field

    func testAFailureStandsOverTheFieldAndIsSaidOnce() async throws {
        try await begin()
        try await choose()
        let errors: [(FfiError, LocalizedText?)] = [
            (.NotConnected, nil), (.Refused(refusal: .changedMeanwhile), L10n.mobile_composer_edit_changed),
        ]
        for (error, text) in errors {
            room.edits.fail(error)
            field.insertText("e")
            said = []
            let count = edit.failures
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
        try await tapSaveOnceItIsOn()
        try await waitUntil("asked") { self.room.edits.saves.count == 3 }
        XCTAssertNil(room.edits.saves[2].base, "it takes the place of whatever is there")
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
