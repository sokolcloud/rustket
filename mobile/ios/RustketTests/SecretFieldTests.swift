import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The field for a password alone on a window. No failure names what stands in it.
@MainActor
final class SecretFieldTests: XCTestCase {
    private var window: UIWindow!
    private var field: SecretField!
    private var lengths: [Int] = []

    override func setUp() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        let page = UIViewController()
        window.rootViewController = page
        window.makeKeyAndVisible()
        field = SecretField(most: 20)
        field.keyboardType = .asciiCapable
        field.frame = CGRect(x: 20, y: 200, width: 300, height: 44)
        page.view.addSubview(field)
        field.edited = { [unowned self] in lengths.append($0.reveal().utf16.count) }
        XCTAssertTrue(field.becomeFirstResponder())
    }

    override func tearDown() async throws {
        field?.resignFirstResponder()
        window?.leave()
        (window, field) = (nil, nil)
    }

    private func paste(_ text: String) { field.paste(itemProviders: [NSItemProvider(object: text as NSString)]) }

    private func holds(_ text: String) -> Bool { field.text == text }

    func testAPasteLosesTheLineBreaksAtItsEndsAlone() async throws {
        let cases = [
            ("\n\r\namber copper\r\n\n", "amber copper"), ("amber\r\ncopper", "amber copper"),
            ("amber\ncopper", "amber copper"), (" amber\tcopper ", " amber\tcopper "),
            ("amber \n", "amber "), ("amber\u{2028}", "amber\u{2028}"),
        ]
        for (number, (text, wanted)) in cases.enumerated() {
            field.empty()
            paste(text)
            try await waitUntil("pasted \(number)") { self.field.text?.isEmpty == false }
            XCTAssertTrue(holds(wanted), "another text, number \(number)")
            XCTAssertEqual(lengths.last, wanted.utf16.count)
        }
        // Behind what stands there, and in place of what is chosen.
        field.empty()
        field.insertText("one")
        paste("\ntwo\n")
        try await waitUntil("behind it") { self.holds("onetwo") }
        field.selectAll(nil)
        paste("six\n")
        try await waitUntil("in its place") { self.holds("six") }
    }

    /// iOS drops the whole text at the first change after such a tap.
    func testATapBackIntoItLosesNothing() async throws {
        field.insertText("abc")
        for (change, wanted) in [("d", "abcd"), (nil, "abc")] as [(String?, String)] {
            field.resignFirstResponder()
            XCTAssertTrue(field.becomeFirstResponder())
            XCTAssertTrue(holds(change == nil ? "abcd" : "abc"), "another text after the tap")
            if let change { field.insertText(change) } else { field.deleteBackward() }
            XCTAssertTrue(holds(wanted), "another text after the change")
            XCTAssertEqual(lengths.last, wanted.count)
        }
    }

    func testWhatHasNoRoomIsNotTakenAtAll() async throws {
        field.insertText(String(repeating: "a", count: 19))
        paste("bcd")
        // Only bounds the time in which nothing may come.
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(field.text?.count, 19)
        paste("b")
        try await waitUntil("it has room") { self.field.text?.count == 20 }
        XCTAssertFalse(
            field.textField(field, shouldChangeCharactersIn: NSRange(location: 20, length: 0), replacementString: "c"))
        XCTAssertTrue(
            field.textField(field, shouldChangeCharactersIn: NSRange(location: 0, length: 2), replacementString: "de"))
        // A flag is four units.
        let (three, flag) = (NSRange(location: 0, length: 3), "\u{1F1F9}\u{1F1ED}")
        XCTAssertFalse(field.textField(field, shouldChangeCharactersIn: three, replacementString: flag))
        XCTAssertEqual(UnlockModel.most, 1024)
    }

    func testItTakesNothingWhileItRests() async throws {
        field.insertText("abc")
        field.isResting = true
        paste("def")
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(holds("abc"))
        XCTAssertTrue(field.isFirstResponder)
        XCTAssertFalse(
            field.textField(field, shouldChangeCharactersIn: NSRange(location: 3, length: 0), replacementString: "d"))
    }

    /// The keyboard was put away while the password is being checked.
    func testATapBackIntoItWhileItRestsLosesNothing() async throws {
        field.insertText("abc")
        field.isResting = true
        field.resignFirstResponder()
        XCTAssertTrue(field.becomeFirstResponder())
        XCTAssertTrue(holds("abc"), "another text after the tap")
        XCTAssertFalse(
            field.textField(field, shouldChangeCharactersIn: NSRange(location: 3, length: 0), replacementString: "d"))
        field.isResting = false
        field.insertText("d")
        XCTAssertTrue(holds("abcd"), "another text after the change")
        XCTAssertEqual(lengths.last, 4)
    }

    func testNothingBringsBackWhatWasEmptied() async throws {
        field.insertText("abc")
        field.empty()
        XCTAssertTrue(holds(""))
        XCTAssertNotEqual(field.undoManager?.canUndo, true)
    }

    func testWhatTheSystemIsTold() async throws {
        XCTAssertTrue(field.isSecureTextEntry)
        XCTAssertNil(field.textContentType)
        XCTAssertEqual(field.autocorrectionType, .no)
        XCTAssertEqual(field.autocapitalizationType, .none)
        XCTAssertEqual(field.spellCheckingType, .no)
        XCTAssertEqual(field.smartQuotesType, .no)
        XCTAssertEqual(field.smartDashesType, .no)
        XCTAssertEqual(field.smartInsertDeleteType, .no)
        XCTAssertEqual(field.inlinePredictionType, .no)
        field.insertText("walnut")
        var dumped = ""
        dump(field as Any, to: &dumped)
        for text in [String(describing: field!), String(reflecting: field!), field.debugDescription, dumped] {
            XCTAssertFalse(text.contains("walnut"), "printed")
        }
        XCTAssertFalse(field.accessibilityValue?.contains("walnut") ?? false, "told")
    }
}
