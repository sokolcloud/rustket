import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The sheet of a report on screen. No failure names its text.
final class ReportSheetTests: PersonPageTestCase {
    private let most = Int(reportMaxChars())

    override func tearDown() async throws {
        if let sheet = sheet?.view { sheet.endEditing(true) }
        try await super.tearDown()
    }

    /// With the keyboard, which a hosted test opens by hand.
    private func typing() async throws -> (model: ReportModel, field: ReportField) {
        let (model, field) = try await report()
        field.keyboardType = .asciiCapable
        XCTAssertTrue(field.becomeFirstResponder())
        return (model, field)
    }

    func testBothComeInThePlaceOfTheMenu() async throws {
        try await openRoom()
        for (entry, title) in [
            (MenuEntry.report, L10n.room_timeline_report_title),
            (.reportUser, L10n.moderation_report_user_title(user: "bob")),
        ] {
            acts.more("29", 29_000, nil)
            try await waitUntil("the menu") { self.isThere("sheet.menu") }
            let menu = try XCTUnwrap(sheet)
            let id = "menu.\(entry)"
            try await waitUntil("the entry") {
                if self.element(id) != nil { return true }
                if let list = self.scroll(menu.view) {
                    list.contentOffset.y = max(0, list.contentSize.height - list.bounds.height)
                }
                return false
            }
            element(id)?.activate()
            try await waitUntil("the report") { self.isThere("report.sheet") }
            XCTAssertNil(menu.presentingViewController)
            let texts = Ear.elements(try XCTUnwrap(sheet).view).map(\.label)
            XCTAssertTrue(texts.contains(Texts.english.resolve(title)))
            try await press("sheet.close")
            try await nothing("closed")
            XCTAssertNil(people.over)
        }
    }

    private func scroll(_ view: UIView) -> UIScrollView? {
        (view as? UIScrollView) ?? view.subviews.lazy.compactMap(scroll).first
    }

    func testAReportFromTheCardComesInItsPlace() async throws {
        try await openRoom()
        try await card()
        let old = try XCTUnwrap(sheet)
        try await press("card.report")
        try await waitUntil("the report") { self.isThere("report.sheet") }
        XCTAssertNil(old.presentingViewController)
        try field().insertText("x")
        try await press("report.send")
        try await nothing("sent")
        XCTAssertTrue(server.deeds == [.reportUser("u-bob")])
    }

    func testSendTakesNoBlankTextAndTheLeftComesLate() async throws {
        try await openRoom()
        let (_, field) = try await report()
        XCTAssertFalse(isOn("report.send"))
        field.insertText("  \n ")
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertFalse(isOn("report.send"))
        XCTAssertNil(element("report.left"))
        field.insertText("words")
        try await waitUntil("it works") { self.isOn("report.send") }
        field.selectAll(nil)
        field.insertText(String(repeating: "a", count: most - 101))
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertNil(element("report.left"))
        field.insertText("a")
        try await waitUntil("how many are left") { self.element("report.left") != nil }
        XCTAssertEqual(element("report.left")?.label, Texts.english.resolve(L10n.mobile_report_left(n: "100")))
    }

    func testTheFieldGrowsAndIsNeverCut() async throws {
        try await openRoom()
        let (_, field) = try await typing()
        let empty = field.bounds.height
        for _ in 0..<12 { field.insertText("a line\n") }
        try await waitUntil("it grows") { field.bounds.height > empty * 1.5 }
        try await waitUntil("all of it") { field.bounds.height >= field.contentSize.height - 1 }
        for _ in 0..<40 { field.insertText("a line\n") }
        // The keyboard is another window's: what is free ends at the page's own guide.
        func isCursorInSight() -> Bool {
            guard let end = field.selectedTextRange?.end, let sheet else { return false }
            let cursor = field.convert(field.caretRect(for: end), to: sheet.view)
            return cursor.minY > 40 && cursor.maxY <= sheet.view.keyboardLayoutGuide.layoutFrame.minY + 1
        }
        try await waitUntil("the cursor is in sight") { isCursorInSight() }
        field.resignFirstResponder()
        let page = try XCTUnwrap(scroll(XCTUnwrap(sheet).view))
        page.contentOffset.y = -page.adjustedContentInset.top
        try await waitUntil("the top") { !isCursorInSight() }
        XCTAssertTrue(field.becomeFirstResponder())
        try await waitUntil("the cursor is in sight with the keyboard") { isCursorInSight() }
    }

    func testTheLimitCutsWhatCameAndTheCursorStaysThere() async throws {
        try await openRoom()
        let (model, field) = try await report()
        field.insertText(String(repeating: "a", count: most - 2))
        field.selectedRange = NSRange(location: 5, length: 0)
        field.insertText("bcde")
        XCTAssertEqual(field.text.unicodeScalars.count, most)
        XCTAssertTrue(field.text.hasPrefix("aaaaabca"))
        XCTAssertEqual(field.selectedRange, NSRange(location: 7, length: 0))
        XCTAssertTrue(model.text == field.text)
        XCTAssertFalse(field.undoManager?.canUndo ?? false, "shaking the phone brings it back")
    }

    func testAWordBeingComposedIsCutOnlyWhenItIsDone() async throws {
        try await openRoom()
        let (model, field) = try await typing()
        let start = String(repeating: "a", count: most - 2)
        field.insertText(start)
        for word in ["に", "にほ", "にほんご"] {
            field.setMarkedText(word, selectedRange: NSRange(location: (word as NSString).length, length: 0))
            XCTAssertNotNil(field.markedTextRange, "it was ended")
            XCTAssertTrue(field.text == start + word, "it was cut")
        }
        XCTAssertTrue(model.text == start)
        field.unmarkText()
        XCTAssertTrue(field.text == start + "にほ" && model.text == field.text)
    }

    /// "Send" ends the word: it goes with the rest.
    func testAWordBeingComposedIsSentToo() async throws {
        try await openRoom()
        let (_, field) = try await typing()
        field.insertText("one ")
        field.setMarkedText("にほんご", selectedRange: NSRange(location: 4, length: 0))
        try await press("report.send")
        try await nothing("sent")
        XCTAssertTrue(ofRoom.texts == ["one にほんご"])
    }

    func testOnItsWayNothingClosesItAndTheEndTakesItAway() async throws {
        try await openRoom()
        let (model, field) = try await report()
        let gate = self.gate()
        ofRoom.onReport { await gate.pass() }
        field.insertText("words")
        try await press("report.send")
        try await waitUntil("on its way") { model.isSending && !field.isEditable && !self.isOn("sheet.close") }
        let page = try XCTUnwrap(sheet)
        let presentation = try XCTUnwrap(page.presentationController)
        XCTAssertFalse(page.presentationControllerShouldDismiss(presentation), "a drag closes it")
        element("sheet.close")?.activate()
        element("report.send")?.activate()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertTrue(isThere("report.sheet"))
        XCTAssertEqual(ofRoom.deeds.count, 1)
        gate.open()
        try await nothing("sent")
        XCTAssertNil(people.over)
        try await waitUntil("told") { self.stage.app.messages.current != nil }
    }

    /// The system can take it away all the same: it comes again, with the text.
    func testASheetThatWasTakenAwayWhileSendingComesAgain() async throws {
        try await openRoom()
        let (_, field) = try await report()
        let gate = self.gate()
        ofRoom.onReport {
            await gate.pass()
            throw FfiError.NotConnected
        }
        field.insertText("words")
        try await press("report.send")
        let old = try XCTUnwrap(sheet)
        try await waitUntil("on its way") { self.people.report?.isSending == true }
        old.presentingViewController?.dismiss(animated: false)
        try await waitUntil("it is back") { self.isThere("report.sheet") && self.sheet !== old }
        gate.open()
        try await waitUntil("the failure") { self.element("report.said") != nil }
        XCTAssertTrue(try self.field().text == "words")
    }

    func testAFailureStandsAtTheFieldAndTheTextStays() async throws {
        try await openRoom()
        let (model, field) = try await report()
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        ofRoom.onReport { throw FfiError.Timeout }
        field.insertText("words")
        try await press("report.send")
        try await waitUntil("the failure") { self.element("report.said") != nil }
        XCTAssertTrue(element("report.said")?.label == model.said.map { Texts.english.resolve($0.text) })
        XCTAssertTrue(said == [try XCTUnwrap(model.said).text])
        XCTAssertFalse(isOn("report.send"), "a second tap sends it once more")
        XCTAssertTrue(field.text == "words")
        try await waitUntil("one can write again") { field.isEditable }
        ofRoom.onReport {}
        try await press("report.send")
        try await nothing("sent")
        XCTAssertTrue(ofRoom.texts == ["words", "words"])
    }

    func testNothingPrintsTheText() async throws {
        try await openRoom()
        let (_, field) = try await report()
        field.insertText("a secret")
        var out = "\(field) \(field.debugDescription)"
        dump(field, to: &out)
        dump(people, to: &out)
        XCTAssertFalse(out.contains("secret"))
    }
}
