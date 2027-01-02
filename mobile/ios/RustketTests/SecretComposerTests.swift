import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The field of an encrypted room: its lock, the time in which its keys load, and what leaves it by its own menu. No
/// failure names a text.
@MainActor
final class SecretComposerTests: XCTestCase {
    private var stage: RoomStage!
    private var room: FakeRoom!
    /// The seconds of the line pass when the test says so.
    private var clock = ManualClock()
    private var said: [LocalizedText] = []
    private var told: [String] = []
    private var copied: [Clipboard.Copy] = []
    /// How often a field gave up the keyboard.
    private var ends = 0
    private var observer: (any NSObjectProtocol)?

    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
    private static let encrypted = Records.header(encrypted: true)
    private static let loading = Records.header(send: .encryptionRequired(block: .keysLoading), encrypted: true)
    private static let waiting = Records.header(send: .encryptionRequired(block: .waitingKeys), encrypted: true)
    private static let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
    private static let agreed = Records.header(sending: .agreed)

    override func setUp() async throws {
        try Ear.listen()
        Say.said = { [weak self] in self?.said.append($0) }
        Say.told = { [weak self] in self?.told.append($0) }
        Clipboard.heard = { [weak self] in self?.copied.append($0) }
        observer = NotificationCenter.default.addObserver(
            forName: UITextView.textDidEndEditingNotification, object: nil, queue: nil
        ) { [weak self] _ in MainActor.assumeIsolated { self?.ends += 1 } }
    }

    override func tearDown() async throws {
        if let observer { NotificationCenter.default.removeObserver(observer) }
        (Say.said, Say.told, Clipboard.heard) = (nil, nil, nil)
        stage?.page?.field.resignFirstResponder()
        try await stage?.close()
        (stage, room) = (nil, nil)
    }

    private var page: WritingController { stage.page! }
    private var composer: ComposerView { page.composer }
    private var field: MessageField { page.field }
    private func words(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }
    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func open(
        _ header: RoomHeader = encrypted, _ size: UIContentSizeCategory = .large, _ language: TextLanguage = .en
    ) async throws {
        stage = try await RoomStage(language, size: size, clock: clock.model)
        let rows = (0..<20).map {
            Records.message("\($0)", at: Int64($0) * 1000, body: RowRecords.plain("\($0) words"))
        }
        room = try await stage.open(Records.timeline(rows).with(header: header))
        // As in `WritingFieldCase`.
        field.keyboardType = .asciiCapable
    }

    /// Until the page shows it.
    private func turn(_ header: RoomHeader) async throws {
        try await stage.publish(room.snapshot().with(header: header), in: room)
        try await stage.frames(3)
    }

    private func pass(_ ms: Int) async throws {
        clock.advance(by: .milliseconds(ms))
        try await stage.frames(3)
    }

    private func type(_ letters: String) { for letter in letters { field.insertText(String(letter)) } }

    private func isOpenField(_ what: String, line: UInt = #line) {
        XCTAssertTrue(field.isFirstResponder && field.isEditable, what, line: line)
        XCTAssertEqual(field.accessibilityIdentifier, "composer.field", what, line: line)
        XCTAssertNil(part("room.bottom"), what, line: line)
        XCTAssertEqual(ends, 0, what, line: line)
    }

    // The keys load

    /// As a return to the app does it, with the step in which another member seems to be needed.
    func testWhatIsTypedWhileTheKeysLoadStays() async throws {
        try await open()
        try await stage.openKeyboard()
        type("before ")
        XCTAssertTrue(composer.sendButton.isEnabled)
        let inset = field.textContainerInset
        for (number, header) in [Self.loading, Self.waiting, Self.loading].enumerated() {
            try await turn(header)
            type("letters")
            try await pass(900)
            isOpenField("step \(number)")
            XCTAssertFalse(composer.sendButton.isEnabled || field.maySend, "step \(number)")
            field.send()
            XCTAssertEqual(field.textContainerInset, inset)
            XCTAssertFalse(composer.lock.isHidden, "the lock has gone")
        }
        try await turn(Self.encrypted)
        XCTAssertTrue(field.text == "before letterslettersletters")
        XCTAssertTrue(stage.model?.writing.composer.text == field.text)
        XCTAssertEqual(field.selectedRange.location, field.textStorage.length)
        isOpenField("the keys are there")
        XCTAssertTrue(composer.sendButton.isEnabled, "it rests")
        XCTAssertTrue(room.texts.isEmpty)
        XCTAssertEqual(said.filter { $0 != L10n.e2e_account_state_loading }.map(\.key), [])
        XCTAssertEqual(told.count, 0)
        composer.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("it goes out") { self.room.texts.count == 1 }
        XCTAssertEqual(room.onlyEncrypted, [true])
    }

    /// The password is missing: first the text is off the disk, which is said of it, then the field goes, which is.
    func testARoomThatIsEncryptedUnderATextAndHasNoKeys() async throws {
        try await open(Records.header())
        try await stage.openKeyboard()
        type("words")
        try await turn(Records.header(send: .encryptionRequired(block: .locked), encrypted: true))
        try await waitUntil("said of the text") { self.said == [L10n.mobile_composer_kept_memory] }
        isOpenField("it waits")
        try await pass(1000)
        try await waitUntil("it is closed") { self.part("room.bottom") != nil && !self.field.isEditable }
        try await waitUntil("why is said") { self.said.count > 1 }
        try await stage.frames(60)
        XCTAssertEqual(said, [L10n.mobile_composer_kept_memory, L10n.e2e_composer_locked])
        XCTAssertEqual(told.count, 0)
        XCTAssertTrue(field.text == "words")
    }

    /// There the reason would stand at the list's end, beside the field.
    func testNoReasonStandsBesideAHeldFieldAtTheLargestText() async throws {
        try await open(Self.encrypted, Self.largest)
        try await turn(Self.waiting)
        try await pass(999)
        XCTAssertTrue(composer.value.hasField)
        XCTAssertNil(part("room.bottom"))
        try await pass(1)
        try await waitUntil("it is closed") { !self.composer.value.hasField && self.part("room.bottom") != nil }
    }

    /// Also where encryption was switched on just now and the lock comes.
    func testAWordThatIsComposedStays() async throws {
        for first in [Self.encrypted, Records.header()] {
            try await open(first)
            try await stage.openKeyboard()
            type("one ")
            field.setMarkedText("にほんご", selectedRange: NSRange(location: 4, length: 0))
            for header in [Self.loading, Self.waiting, Self.loading, Self.encrypted] {
                try await turn(header)
                XCTAssertNotNil(field.markedTextRange)
                isOpenField("a word")
            }
            XCTAssertTrue(field.text == "one にほんご")
            XCTAssertFalse(composer.lock.isHidden)
            field.unmarkText()
            XCTAssertTrue(stage.model?.writing.composer.text == "one にほんご")
            field.resignFirstResponder()
            ends = 0
            try await stage.close()
            stage = nil
        }
    }

    func testAWhileIsSaidOnceAndThenTheFieldCloses() async throws {
        try await open()
        try await stage.openKeyboard()
        type("words")
        try await turn(Self.loading)
        try await pass(999)
        XCTAssertNil(part("composer.line"), "at once")
        try await pass(1)
        let sentence = L10n.e2e_account_state_loading
        try await waitUntil("the sentence") { self.part("composer.line")?.label == self.words(sentence) }
        try await waitUntil("it is said") { self.said == [sentence] }
        type("more")
        isOpenField("a while")
        try await turn(Self.waiting)
        try await pass(999)
        isOpenField("the field gives way at once")
        try await pass(1)
        try await waitUntil("it is closed") { self.part("room.bottom") != nil }
        // That the text goes with the app stands behind it.
        let why = words(L10n.e2e_composer_waiting)
        XCTAssertEqual(part("room.bottom")?.label.hasPrefix(why), true)
        try await waitUntil("no keyboard") { !self.field.isFirstResponder && !self.field.isEditable }
        XCTAssertTrue(field.text == "wordsmore")
        XCTAssertTrue(composer.lock.isHidden)
        try await waitUntil("why is said") { self.told.contains { $0.hasPrefix(why) } }
        XCTAssertEqual(said.filter { $0 == sentence }.count, 1)
    }

    func testARightThatIsGoneClosesAtOnce() async throws {
        try await open()
        try await stage.openKeyboard()
        try await turn(Records.header(send: .muted, encrypted: true))
        XCTAssertFalse(composer.value.hasField)
        try await waitUntil("no keyboard") { !self.field.isFirstResponder && !self.field.isEditable }
    }

    // The lock

    /// One stop by ear, and at the largest text the whole width for what is typed.
    func testTheLockIsAPartOfTheField() async throws {
        for (size, language) in [
            (UIContentSizeCategory.large, TextLanguage.en), (Self.largest, .ru), (Self.largest, .th),
        ] {
            try await open(Records.header(), size, language)
            try await stage.openKeyboard()
            let width = field.textContainer.size.width
            XCTAssertTrue(composer.lock.isHidden)
            try await turn(Self.encrypted)
            let spoken = words(L10n.mobile_e2e_composer_encrypted)
            XCTAssertEqual(part("composer.field")?.label, words(L10n.room_composer_placeholder) + ", " + spoken)
            XCTAssertEqual(Ear.elements(stage.window).filter { $0.label.contains(spoken) }.count, 1)
            XCTAssertFalse(composer.lock.isHidden)
            let (lock, box) = (composer.lock.frame, field.frame)
            XCTAssertTrue(composer.bounds.contains(lock))
            for text in ["", "words that are typed, and some more of them for a second line"] {
                if !text.isEmpty { type(text) }
                try await stage.frames(3)
                let prompt = field.caretRect(for: field.beginningOfDocument)
                if size == .large {
                    XCTAssertTrue(box.contains(composer.lock.frame))
                    XCTAssertGreaterThan(composer.convert(prompt, from: field).minX, composer.lock.frame.maxX)
                } else {
                    XCTAssertEqual(field.textContainer.size.width, width, accuracy: 0.5)
                    let others = [field, composer.sendButton, composer.hideButton, composer.attachButton]
                    for other in others where !other.isHidden {
                        XCTAssertFalse(other.frame.intersects(composer.lock.frame))
                    }
                }
            }
            try await turn(Self.asks)
            XCTAssertTrue(composer.lock.isHidden)
            field.resignFirstResponder()
            try await stage.close()
            stage = nil
        }
    }

    /// The lock goes beside a standing text: the thumb is on the button.
    func testTheLockThatGoesIsToldOnce() async throws {
        try await open()
        try await stage.openKeyboard()
        type("words")
        try await turn(Self.agreed)
        XCTAssertTrue(composer.lock.isHidden)
        XCTAssertFalse(composer.sendButton.isEnabled, "it takes the tap that was meant for the lock")
        field.send()
        let now = words(L10n.room_composer_placeholder_room_readable(room: "Lounge"))
        try await waitUntil("it is told") { self.told == [now] }
        XCTAssertEqual(part("composer.field")?.label, now)
        type("more")
        try await pass(799)
        XCTAssertFalse(composer.sendButton.isEnabled)
        try await pass(1)
        try await waitUntil("it takes a tap") { self.composer.sendButton.isEnabled }
        XCTAssertTrue(room.texts.isEmpty)
        composer.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("it goes out") { self.room.texts.count == 1 }
        XCTAssertEqual(room.onlyEncrypted, [false])
        XCTAssertEqual(told.filter { $0 == now }.count, 1)
    }

    /// The text is the one that it was said of.
    func testWhatWasSaidOfAPasteStaysWhenTheLockGoes() async throws {
        try await open()
        try await stage.openKeyboard()
        type("words")
        field.pasteFailed?()
        try await waitUntil("it is said") { self.part("composer.line") != nil }
        let line = part("composer.line")?.label
        try await turn(Self.agreed)
        XCTAssertTrue(composer.lock.isHidden)
        XCTAssertEqual(part("composer.line")?.label, line)
    }

    // What leaves the field

    private final class Drag: NSObject, UITextDragRequest {
        let dragRange = UITextRange()
        let suggestedItems = [UIDragItem(itemProvider: NSItemProvider(object: "words" as NSString))]
        let existingItems: [UIDragItem] = []
        let isSelected = true
        var dragSession: any UIDragSession { fatalError("nobody asks") }
    }

    /// Typed under the lock and taken away. The room is readable by then, and the phone is shaken.
    func testNoUndoBringsBackWhatWasTypedInSecret() async throws {
        for way in ["turned", "asked", "emptied", "undone"] {
            try await open()
            try await stage.openKeyboard()
            type("Walnuts")
            try await stage.frames(20)
            XCTAssertEqual(field.undoManager?.canUndo, true, way)
            let empties = {
                self.field.selectAll(nil)
                self.field.deleteBackward()
                try await self.stage.frames(20)
            }
            if way == "turned" || way == "asked" { try await empties() }
            if way == "asked" {
                try await turn(Self.asks)
                try await stage.frames(20)
            }
            try await turn(Self.agreed)
            try await pass(2000)
            try await stage.openKeyboard()
            if way == "emptied" { try await empties() }
            if way == "undone" {
                for _ in 0..<20 where !field.text.isEmpty {
                    field.undoManager?.undo()
                    try await stage.frames(3)
                }
                XCTAssertTrue(field.text.isEmpty)
                try await stage.frames(3)
                field.undoManager?.redo()
                try await stage.frames(3)
                XCTAssertTrue(field.text.isEmpty, way)
            }
            for _ in 0..<4 where field.undoManager?.canUndo == true {
                // The one after would take the letters away again.
                field.undoManager?.undo()
                try await stage.frames(3)
                XCTAssertTrue(field.text.isEmpty && stage.model?.writing.composer.text.isEmpty == true, way)
            }
            XCTAssertTrue(room.drafts.allSatisfy(\.isEmpty), way)
            // What is typed now can be undone.
            type("new")
            try await stage.frames(20)
            XCTAssertEqual(field.undoManager?.canUndo, true, way)
            field.resignFirstResponder()
            try await stage.close()
            stage = nil
        }
    }

    /// The choice in the menu of a message that has failed.
    func testACopyOfAMessageThatHasFailedStaysOnThisPhone() async throws {
        try await open()
        let failed = Records.message(
            "f", at: 30_000, body: RowRecords.plain("Walnuts"), mine: true,
            delivery: .failed(error: FfiError.NotConnected.info()))
        let now = room.snapshot()
        try await stage.publish(
            Records.timeline(now.rows + [failed], version: now.version + 1).with(header: Self.encrypted), in: room)
        try await waitUntil("the row") { self.part("row.f") != nil }
        let row = try XCTUnwrap(part("row.f"))
        let name = words(L10n.room_timeline_act_copy_text)
        let action = try XCTUnwrap(
            (row.own + (row.object.accessibilityCustomActions ?? [])).first { $0.name == name })
        _ = action.actionHandler?(action)
        try await waitUntil("copied") { !self.copied.isEmpty }
        XCTAssertEqual(copied.map(\.staysHere), [true])
    }

    /// The room is encrypted under an edit: new messages could be written, but the edit cannot be saved.
    func testAnEditUnderWhichTheRoomIsEncrypted() async throws {
        try await open(Records.header())
        let own = Records.message("own", at: 30_000, body: RowRecords.plain("mine"), mine: true)
        let now = room.snapshot()
        try await stage.publish(
            Records.timeline(now.rows + [own], version: now.version + 1).with(header: Records.header()), in: room)
        stage.model?.edit("own")
        try await waitUntil("the edit") { self.stage.model?.writing.edit.isOpen == true }
        try await stage.openKeyboard()
        type(" more")
        try await pass(1000)
        try await waitUntil("it can be saved") { self.composer.sendButton.isEnabled }
        try await turn(Self.encrypted)
        let why = L10n.mobile_refusal_encrypted
        try await waitUntil("why") { self.part("composer.line")?.label == self.words(why) }
        try await waitUntil("it is said") { self.said.last == why }
        XCTAssertFalse(composer.sendButton.isEnabled || field.maySend)
        XCTAssertTrue(composer.lock.isHidden)
        XCTAssertTrue(field.isEditable && field.isFirstResponder)
        field.send()
        try await stage.frames(10)
        XCTAssertEqual(room.edits.saves.count, 0)
        try await turn(Self.agreed)
        try await waitUntil("it can be saved again") { self.composer.sendButton.isEnabled }
    }

    func testItsTextStaysOnThisPhone() async throws {
        try await open()
        try await stage.openKeyboard()
        type("one two")
        field.selectedRange = NSRange(location: 0, length: 0)
        field.copy(nil)
        field.cut(nil)
        XCTAssertTrue(copied.isEmpty, "nothing was selected")
        field.selectedRange = NSRange(location: 0, length: 3)
        field.copy(nil)
        XCTAssertTrue(copied.last?.words == "one")
        XCTAssertTrue(field.text == "one two")
        field.selectedRange = NSRange(location: 3, length: 4)
        field.cut(nil)
        XCTAssertTrue(copied.last?.words == " two")
        XCTAssertTrue(field.text == "one" && stage.model?.writing.composer.text == "one")
        XCTAssertEqual(copied.map(\.staysHere), [true, true])
        XCTAssertTrue(field.textDragDelegate === field)
        XCTAssertTrue(field.textDraggableView(field, itemsForDrag: Drag()).isEmpty)
        // It was typed under the lock.
        try await turn(Self.agreed)
        XCTAssertTrue(field.textDraggableView(field, itemsForDrag: Drag()).isEmpty)
        field.selectAll(nil)
        field.deleteBackward()
        type("new")
        XCTAssertEqual(field.textDraggableView(field, itemsForDrag: Drag()).count, 1)
    }
}
