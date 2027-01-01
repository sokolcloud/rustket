import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The sheet with the files from the tap on "Send" until it has left the screen, or stays with what was refused.
@MainActor
final class SendSheetLeavesTests: SendFilesStageCase {
    private var words: String? { part("send.words")?.object.accessibilityValue }

    private func typed(in view: UIView) -> UITextView? {
        view as? UITextView ?? view.subviews.lazy.compactMap { self.typed(in: $0) }.first
    }

    /// The sheet with these files and its keyboard, and "caption" typed.
    private func write(_ names: String...) async throws -> UITextView {
        try await open()
        ChosenFiles.take(try names.map { try photo($0) }, from: .photos, into: sheet)
        try await sheetIsThere()
        try await waitUntil("the files are ready") { self.sheet.files.allSatisfy { $0.state == .ready } }
        let field = try XCTUnwrap(typed(in: sheets[0].view), "no field")
        XCTAssertTrue(field.becomeFirstResponder())
        field.insertText("caption")
        try await waitUntil("the words") { self.sheet.words == "caption" }
        try await waitUntil("the button is on") {
            self.sheet.canSend && self.sheet.restsUntil == nil
                && self.part("send.go")?.object.accessibilityTraits.contains(.notEnabled) == false
        }
        return field
    }

    private func tapSend() throws { try XCTUnwrap(part("send.go")).activate() }

    func testAllOfItLooksAsAtTheTapUntilItHasGone() async throws {
        let field = try await write("a.jpg")
        let page = try XCTUnwrap(sheets.first)
        var place = CGRect.zero
        var still = 0
        try await waitUntil("the keyboard is there") {
            let now = field.convert(field.bounds, to: nil)
            (still, place) = (now == place ? still + 1 : 0, now)
            return still > 10 && now.maxY < page.view.bounds.height - 150
        }
        let gate = Gate()
        room.onFile { _ in await gate.pass() }
        try tapSend()
        try await waitUntil("it sends") {
            self.sheet.isSending && self.part("send.cancel")?.object.accessibilityTraits.contains(.notEnabled) == true
        }
        // The keyboard stays, and nothing goes into the field.
        field.insertText(" and more")
        try await waitUntil("the words are back") { field.text == "caption" }
        XCTAssertTrue(field.isFirstResponder, "the keyboard has gone before the sheet")
        XCTAssertEqual(field.convert(field.bounds, to: nil).minY, place.minY, accuracy: 1)
        var seen = 0
        var bare = 0
        gate.open()
        try await waitUntil("it leaves") {
            if self.sheet.isOpen { return false }
            guard page.isShown, page.view.window != nil else { return true }
            seen += 1
            let isWhole =
                Ear.element("send.file.1", in: page.view)?.label.contains("a.jpg") == true
                && Ear.element("send.go", in: page.view) != nil && field.text == "caption"
            if !isWhole { bare += 1 }
            return false
        }
        XCTAssertGreaterThan(seen, 2, "nobody has seen it leave")
        XCTAssertEqual(bare, 0, "without its file or its words, of \(seen)")
        XCTAssertTrue(room.files.map(\.options.text) == ["caption"], "other words went")
        try await nothingIsThere()
        // Nothing is left of it for the next one.
        try await choose("b.jpg")
        try await sheetIsThere()
        XCTAssertTrue(sheet.words.isEmpty)
        XCTAssertTrue(typed(in: sheets[0].view)?.text.isEmpty == true, "the words of the last one")
        XCTAssertNil(part("send.file.2"))
    }

    /// The first file has gone with the words, and the second one stays.
    func testARefusedFileStaysAndTheFieldTakesWordsAtOnce() async throws {
        let field = try await write("a.jpg", "b.jpg")
        let gate = Gate()
        room.onFile { file in
            guard file.name.hasPrefix("b") else { return }
            await gate.pass()
            throw FfiError.Server(reason: "no")
        }
        try tapSend()
        try await waitUntil("the first has gone") { self.sheet.files.count == 1 }
        try await settle()
        XCTAssertTrue(part("send.file.1")?.label.contains("a.jpg") == true, "it went before the others were through")
        XCTAssertNotNil(part("send.file.2"))
        XCTAssertTrue(field.text == "caption", "its words went")
        gate.open()
        try await waitUntil("one is left") { self.part("send.file.2") == nil }
        XCTAssertTrue(part("send.file.1")?.label.contains("b.jpg") == true)
        try await waitUntil("no words") { field.text.isEmpty }
        XCTAssertTrue(sheet.isOpen && !sheet.isSending && sheet.files.count == 1)
        XCTAssertNotNil(part("send.file.1.remove"), "it cannot be taken out")
        XCTAssertTrue(field.isFirstResponder)
        field.insertText("again")
        try await waitUntil("new words") { self.sheet.words == "again" }
    }

    /// What is chosen while the sheet still leaves comes in one of its own.
    func testTheNextFilesGetASheetOfTheirOwn() async throws {
        _ = try await write("a.jpg")
        let first = try XCTUnwrap(sheets.first)
        try tapSend()
        try await waitUntil("it leaves") { !self.sheet.isOpen && first.look.isOver }
        ChosenFiles.take([try photo("b.jpg")], from: .photos, into: sheet)
        try await waitUntil("the next one") {
            if first.isShown, let file = Ear.element("send.file.1", in: first.view) {
                XCTAssertTrue(file.label.contains("a.jpg"), "the next file is in the last sheet")
            }
            return self.sheets.count == 1 && self.sheets[0] !== first && !self.sheets[0].isBeingPresented
        }
        try await waitUntil("its file") { self.part("send.file.1")?.label.contains("b.jpg") == true }
        XCTAssertTrue(typed(in: sheets[0].view)?.text.isEmpty == true, "the words of the last one")
    }

    /// "Cancel" shows no empty sheet either.
    func testACancelledSheetLeavesWhole() async throws {
        _ = try await write("a.jpg")
        let page = try XCTUnwrap(sheets.first)
        try XCTUnwrap(part("send.cancel")).activate()
        XCTAssertFalse(sheet.isOpen)
        var bare = 0
        try await waitUntil("it has gone") {
            guard page.isShown, page.view.window != nil else { return true }
            if Ear.element("send.file.1", in: page.view) == nil { bare += 1 }
            return false
        }
        XCTAssertEqual(bare, 0)
    }
}
