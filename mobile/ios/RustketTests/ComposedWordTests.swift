import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A word that is still being composed when its page goes: it stands in the next one. No failure names a text.
@MainActor
final class ComposedWordTests: XCTestCase {
    private var stage: RoomStage!

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        stage?.page?.field.resignFirstResponder()
        try await stage?.close()
        stage = nil
    }

    private var page: WritingController { stage.page! }
    private var field: MessageField { page.field }
    private var composer: ComposerModel? { stage.model?.writing.composer }
    private let whole = "one にほんご"
    private let timeline = Records.timeline(
        (0..<30).map { Records.message("\($0)", at: Int64($0) * 1000, body: RowRecords.plain("\($0) words")) })

    private func openKeyboard() async throws {
        // As in `WritingFieldCase`.
        field.keyboardType = .asciiCapable
        try await stage.openKeyboard()
    }

    private func mark(_ text: String) {
        field.setMarkedText(text, selectedRange: NSRange(location: (text as NSString).length, length: 0))
        XCTAssertNotNil(field.markedTextRange, "nothing is composed")
    }

    /// Typed, and a word behind it is being composed.
    @discardableResult
    private func begin(other: Bool = false) async throws -> FakeRoom {
        stage = try await RoomStage(hasOther: other)
        let room = try await stage.open(timeline)
        try await openKeyboard()
        field.insertText("one ")
        mark("に")
        mark("にほんご")
        XCTAssertTrue(field.text == whole)
        return room
    }

    private func isGone(_ page: WritingController) async throws {
        try await waitUntil("the page is gone") { page.viewIfLoaded?.window == nil }
    }

    /// Opens the room on another page than `old`, which shows this.
    private func opens(_ text: String, after old: WritingController) async throws {
        try await stage.open(timeline)
        try await waitUntil("a new page") { self.stage.page.map { $0 !== old } ?? false }
        try await waitUntil("the word is there") { self.field.text == text }
        XCTAssertTrue(composer?.text == text)
        XCTAssertNil(field.markedTextRange)
        // What the older page still does counts no more.
        old.field.insertText("x")
        XCTAssertTrue(field.text == text && composer?.text == text)
    }

    /// The field has another owner then: the word is the draft's, and the text of the message stands there whole.
    func testAnEditTakesTheFieldFromUnderTheWord() async throws {
        try await begin()
        let model = try XCTUnwrap(stage.model)
        model.edit("3")
        try await waitUntil("the edit") { model.writing.edit.isOpen }
        XCTAssertTrue(field.text == "old")
        XCTAssertNil(field.markedTextRange)
        XCTAssertTrue(composer?.text == whole)
        field.insertText("er")
        XCTAssertTrue(model.writing.edit.text == "older" && composer?.text == whole)
        model.endEdit()
        model.answer(try XCTUnwrap(model.writing.edit.question).id, yes: true)
        XCTAssertTrue(field.text == whole)
    }

    func testBackAndLaterInAgain() async throws {
        try await begin()
        let (old, room) = (page, try XCTUnwrap(composer))
        stage.app.setPath([], for: "a")
        try await isGone(old)
        try await waitUntil("the model has all of it") { room.text == self.whole }
        try await opens(whole, after: old)
    }

    /// As the bar's button and the swipe do it.
    func testBackByTheBar() async throws {
        try await begin()
        let old = page
        try XCTUnwrap(old.navigationController).popViewController(animated: true)
        try await isGone(old)
        try await waitUntil("the list") { self.stage.app.places.isEmpty }
        try await opens(whole, after: old)
    }

    func testBackAndAtOnceInAgain() async throws {
        try await begin()
        let old = page
        stage.app.setPath([], for: "a")
        try await opens(whole, after: old)
    }

    func testALinkToAnotherRoom() async throws {
        try await begin()
        let old = page
        stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")])
        try await isGone(old)
        try await waitUntil("the other room") { self.stage.page.map { $0 !== old } ?? false }
        XCTAssertTrue(field.text.isEmpty, "the word stands in another room")
        let other = page
        stage.app.navigator.path = nil
        try await isGone(other)
        try await opens(whole, after: other)
    }

    func testAnotherWorkspace() async throws {
        try await begin(other: true)
        let old = page
        stage.app.select("b")
        try await isGone(old)
        stage.app.select("a")
        try await waitUntil("home") { self.stage.app.showsRooms(of: "a") }
        try await opens(whole, after: old)
    }

    func testARoomThatIsGoneForAMoment() async throws {
        let room = try await begin()
        let old = page
        try room.end(.gone)
        try await isGone(old)
        try await opens(whole, after: old)
    }

    func testARefusedTextThatWaitsBehindTheWord() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(timeline)
        try await openKeyboard()
        let gate = Gate()
        room.onSend { _ in
            await gate.pass()
            throw FfiError.MessageTooLong(max: 5)
        }
        field.insertText("first")
        page.sendButton.sendActions(for: .primaryActionTriggered)
        mark("にほんご")
        gate.open()
        try await waitUntil("the refusal") { self.composer?.failures == 1 }
        XCTAssertTrue(field.text == "にほんご", "written into a word")
        let old = page
        stage.app.setPath([], for: "a")
        try await isGone(old)
        try await opens("first\nにほんご", after: old)
    }

    /// The word ends where the field can only be read, and is the person's again with the field.
    func testARoomThatBecomesReadOnly() async throws {
        let room = try await begin()
        try await stage.publish(timeline.with(header: Records.header(send: .readOnly)), in: room)
        try await waitUntil("nothing can be written") { !self.field.isEditable }
        XCTAssertNil(field.markedTextRange, "still composed in a field that can only be read")
        XCTAssertTrue(field.text == whole)
        XCTAssertTrue(composer?.text == whole, "the model does not have it")
        try await stage.publish(room.snapshot().with(header: Records.header()), in: room)
        try await waitUntil("the field") { self.field.isEditable }
        XCTAssertTrue(field.text == whole)
        let old = page
        stage.app.setPath([], for: "a")
        try await isGone(old)
        try await opens(whole, after: old)
    }

    func testNothingPrintsTheWord() async throws {
        try await begin()
        for value in [field, page, stage.model as Any, composer as Any, stage.app] as [Any] {
            var printed = "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
            XCTAssertFalse(printed.contains("にほ"), "printed by \(type(of: value))")
        }
    }
}
