import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The field for a message: whose text it is, and what goes in and out of it.
final class WritingFieldTests: WritingFieldCase {
    // 4a

    func testASendWhileAWordIsComposed() async throws {
        let owner = try await openField()
        for before in ["", "so "] {
            for (name, letters, _) in Self.words {
                field.insertText(before)
                mark(letters)
                let shown: String = field.text
                XCTAssertTrue(shown == before + letters, name)
                XCTAssertTrue(page.sendButton.isEnabled, name)
                page.sendButton.sendActions(for: .primaryActionTriggered)
                XCTAssertTrue(owner.sent.last == shown, "\(name): another text was sent")
                XCTAssertTrue(owner.known.last == shown, "\(name): the word was not ended before the send")
                XCTAssertNil(field.markedTextRange, name)
                let end = CACurrentMediaTime() + 1
                while CACurrentMediaTime() < end {
                    XCTAssertTrue(field.text.isEmpty, "\(name): a text came back")
                    XCTAssertTrue(owner.text.isEmpty, name)
                    try await frames(5)
                }
                XCTAssertFalse(page.sendButton.isEnabled, name)
            }
        }
        XCTAssertEqual(owner.sent.count, 8)
        print("writing: 4a \(owner.sent.count) sends with a composed word: sent as shown, empty for 1 s")
    }

    func testABlankFieldSendsNothing() async throws {
        let owner = try await openField()
        XCTAssertFalse(page.sendButton.isEnabled)
        for text in ["", " ", "\n \n"] {
            field.insertText(text)
            XCTAssertFalse(page.sendButton.isEnabled)
            field.send()
        }
        XCTAssertEqual(owner.sent.count, 0)
        XCTAssertEqual(field.text.count, 4, "it was cleared")
        field.insertText("a")
        XCTAssertTrue(page.sendButton.isEnabled)
    }

    func testTheKeysOfAHardwareKeyboard() async throws {
        let owner = try await openField()
        func command() -> UIKeyCommand? {
            field.keyCommands?.first { $0.input == "\r" && $0.modifierFlags == .command }
        }
        field.insertText("a")
        mark("ni")
        XCTAssertNil(command(), "it would take the key that chooses a word")
        field.unmarkText()
        let key = try XCTUnwrap(command())
        XCTAssertTrue(UIApplication.shared.sendAction(try XCTUnwrap(key.action), to: nil, from: key, for: nil))
        XCTAssertTrue(owner.sent == ["ani"])
        field.insertText("\n")
        XCTAssertEqual(owner.sent.count, 1)
        XCTAssertTrue(field.text == "\n")
    }

    // 5

    func testUndoBringsNoTextBack() async throws {
        let owner = try await openField()
        let undo = try XCTUnwrap(field.undoManager)
        func undoAll(_ what: String, _ text: String) async throws {
            XCTAssertFalse(undo.canUndo, what)
            XCTAssertFalse(undo.canRedo, what)
            for _ in 1...3 where undo.canUndo { undo.undo() }
            try await frames(5)
            XCTAssertFalse(undo.canUndo, "\(what), later")
            XCTAssertTrue(field.text == text, "\(what): another text")
        }
        for letter in ["a", "b", " ", "c"] { field.insertText(letter) }
        try await frames(5)
        XCTAssertTrue(undo.canUndo, "the test has nothing to undo")
        field.send()
        try await undoAll("after a send", "")
        for letter in ["d", "e"] { field.insertText(letter) }
        try await frames(5)
        XCTAssertTrue(undo.canUndo)
        owner.putInFront("back ")
        try await undoAll("after a write", "back de")
        // What is typed after it can be taken back, and no more than that.
        field.insertText("f")
        try await frames(5)
        for _ in 1...5 where undo.canUndo { undo.undo() }
        XCTAssertTrue(field.text == "back de", "undone past the write")
        // A write that waited goes in while the system is still busy with the word: that leaves an undo of its own.
        for (name, letters, word) in Self.words {
            field.send()
            mark(letters)
            owner.putInFront("back ")
            field.insertText(word)
            try await waitUntil("the write") { !self.field.isHolding }
            try await undoAll("\(name), a write behind a word", "back " + word)
        }
        print("writing: 5 undo after a send, a write, a write that waited: nothing to undo, no text came back")
    }

    // 4

    /// The system changes nothing by itself but what the person has switched on: no word that nobody typed.
    func testWhatTheSystemMayDo() async throws {
        _ = try await openField()
        XCTAssertEqual(field.inlinePredictionType, .no)
        XCTAssertEqual(field.smartQuotesType, .no)
        XCTAssertEqual(field.smartDashesType, .no)
        XCTAssertEqual(field.autocorrectionType, .default)
        XCTAssertEqual(field.spellCheckingType, .default)
        XCTAssertFalse(field.allowsEditingTextAttributes)
        if #available(iOS 18.0, *) {
            XCTAssertEqual(field.writingToolsBehavior, .none)
            XCTAssertFalse(field.supportsAdaptiveImageGlyph)
        }
    }

    // 6

    /// The same numbers in every run.
    private struct Seeded: RandomNumberGenerator {
        var state: UInt64
        mutating func next() -> UInt64 {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return state ^ (state >> 29)
        }
    }

    func testTheAppWritesWhileSomebodyTypes() async throws {
        let owner = try await openField()
        var numbers = Seeded(state: 7)
        let letters = Array("abcdefghijklmnopqrstuvwxyz ")
        var (typed, front) = ("", "")
        // By the time, not by the number of the key: between two keys too.
        var writes = (1...25).map { _ in Double.random(in: 0..<5, using: &numbers) }.sorted()
        let count = writes.count
        let start = CACurrentMediaTime()
        for number in 0..<100 {
            let letter = String(letters[Int.random(in: 0..<letters.count, using: &numbers)])
            field.insertText(letter)
            typed += letter
            XCTAssertEqual(cursorFromEnd, 0)
            while true {
                let now = CACurrentMediaTime() - start
                if let next = writes.first, next <= now {
                    writes.removeFirst()
                    let new = "<\(writes.count)>"
                    owner.putInFront(new)
                    front = new + front
                    XCTAssertEqual(cursorFromEnd, 0, "the cursor is not at the end of what was typed")
                    continue
                }
                let left = min(Double(number + 1) * 0.05, writes.first ?? 5) - now
                if now >= Double(number + 1) * 0.05 { break }
                try await Task.sleep(for: .seconds(max(0.001, left)))
            }
        }
        for _ in writes {
            front = "<late>" + front
            owner.putInFront("<late>")
        }
        XCTAssertTrue(field.text == front + typed, "a letter is lost or stands twice")
        XCTAssertTrue(owner.text == front + typed, "the owner knows another text")
        XCTAssertEqual(cursorFromEnd, 0)
        XCTAssertEqual(field.version, UInt64(count))
        let time = CACurrentMediaTime() - start
        print("writing: 6 \(typed.count) letters in \(String(format: "%.1f", time)) s, \(count) writes: none lost")
    }

    func testAnOldVersionWritesNothing() async throws {
        _ = try await openField()
        field.write("one", version: 3)
        field.insertText("!")
        for version in [3, 2, 0] as [UInt64] { field.write("two", version: version) }
        XCTAssertTrue(field.text == "one!")
        field.selectedRange = NSRange(location: 1, length: 1)
        field.write("more one!", version: 4)
        XCTAssertEqual(field.selectedRange, NSRange(location: 6, length: 1))
    }

    // 6b

    func testAWriteWaitsUntilAWordIsComposed() async throws {
        let owner = try await openField()
        var count = 0
        for (name, letters, word) in Self.words {
            for (before, after) in [("", ""), ("one ", ""), ("one ", " two")] {
                for (what, end) in [("chosen", word), ("changed", letters + "x"), ("kept", letters), ("deleted", "")] {
                    count += 1
                    field.insertText(before + after)
                    field.selectedRange = NSRange(location: (before as NSString).length, length: 0)
                    mark(String(letters.prefix(1)))
                    owner.putInFront("back\n")
                    mark(letters)
                    let place = "\(name), \(what), \(before.count)+\(after.count)"
                    XCTAssertTrue(field.text == before + letters + after, "\(place): written into a word")
                    XCTAssertTrue(field.isHolding, place)
                    switch what {
                    case "chosen": field.insertText(end)
                    case "changed":
                        mark(end)
                        field.unmarkText()
                    case "deleted": field.setMarkedText("", selectedRange: NSRange(location: 0, length: 0))
                    default: field.unmarkText()
                    }
                    try await waitUntil("the write") { !self.field.isHolding }
                    XCTAssertTrue(field.text == "back\n" + before + end + after, "\(place): another text")
                    XCTAssertTrue(owner.text == "back\n" + before + end + after, "\(place): the owner knows another")
                    XCTAssertEqual(cursorFromEnd, (after as NSString).length, place)
                    XCTAssertEqual(field.undoManager?.canUndo, false, place)
                    field.send()
                    XCTAssertTrue(field.text.isEmpty, place)
                }
            }
        }
        print("writing: 6b \(count) writes into a composed word: whole in front, the word behind")
    }

    func testASendWhileAWriteWaitsOnlyWrites() async throws {
        let owner = try await openField()
        mark("ni")
        owner.putInFront("back ")
        field.send()
        XCTAssertEqual(owner.sent.count, 0, "a text was sent that nobody has seen")
        XCTAssertTrue(field.text == "back ni")
        XCTAssertNil(field.markedTextRange)
        field.send()
        XCTAssertTrue(owner.sent == ["back ni"])
        XCTAssertTrue(field.text.isEmpty)
    }

    // 7

    func testOnlyPlainTextGoesIn() async throws {
        let owner = try await openField()
        let picture = UIGraphicsImageRenderer(size: CGSize(width: 40, height: 40)).image {
            UIColor.red.setFill()
            $0.fill(CGRect(x: 0, y: 0, width: 40, height: 40))
        }
        paste(NSItemProvider(object: picture))
        paste(NSItemProvider(item: try XCTUnwrap(picture.pngData()) as NSData, typeIdentifier: "public.png"))
        // The next paste goes in: the picture's would have by then.
        let styled = NSMutableAttributedString(
            string: "styled words",
            attributes: [.font: UIFont.boldSystemFont(ofSize: 40), .foregroundColor: UIColor.red])
        styled.append(NSAttributedString(attachment: NSTextAttachment(image: picture)))
        paste(NSItemProvider(object: styled))
        try await waitUntil("the paste") { !self.field.text.isEmpty }
        try await frames(30)
        let text: String = field.text
        print("writing: 7 a picture: nothing; styled words: \(text.utf16.count) units")
        XCTAssertTrue(text.hasPrefix("styled words"))
        var attachments = 0
        field.textStorage.enumerateAttributes(in: NSRange(location: 0, length: field.textStorage.length)) {
            attributes, _, _ in
            if attributes[.attachment] != nil { attachments += 1 }
            XCTAssertEqual((attributes[.font] as? UIFont)?.pointSize, field.font?.pointSize)
            XCTAssertNotEqual(attributes[.foregroundColor] as? UIColor, .red)
        }
        XCTAssertEqual(attachments, 0)
        XCTAssertFalse(text.unicodeScalars.contains("\u{FFFC}"), "a sign for the picture")
        XCTAssertTrue(owner.text == text)
    }

    /// Some programs copy no plain text beside it.
    func testStyledTextAloneGivesItsWords() async throws {
        let owner = try await openField()
        let styled = NSAttributedString(
            string: "styled words", attributes: [.font: UIFont.boldSystemFont(ofSize: 40)])
        let data = try styled.data(
            from: NSRange(location: 0, length: styled.length),
            documentAttributes: [.documentType: NSAttributedString.DocumentType.rtf])
        paste(NSItemProvider(item: data as NSData, typeIdentifier: "public.rtf"))
        try await waitUntil("the paste") { !self.field.text.isEmpty }
        XCTAssertTrue(field.text == "styled words")
        XCTAssertTrue(owner.text == "styled words")
        // Read by a browser's engine, which could load what it names: not offered at all.
        let page = NSItemProvider(item: Data("<b>words</b>".utf8) as NSData, typeIdentifier: "public.html")
        XCTAssertFalse(field.canPaste([page]), "a paste that would do nothing is offered")
        XCTAssertTrue(field.canPaste([NSItemProvider(item: data as NSData, typeIdentifier: "public.rtf")]))
    }

    // 8

    func testTheLargestTextOnATurnedPhone() async throws {
        for (size, name) in [(UIContentSizeCategory.accessibilityExtraExtraExtraLarge, "largest"), (.large, "usual")] {
            try await open(100_000..<100_100, size: size) { if $0.lines > 4 { $0.lines = 1 } }
            field.insertText("one\ntwo\nthree\nfour\nfive\nsix")
            try await turn(.landscapeRight)
            for strip in [0, 60] as [CGFloat] {
                page.cover(top: strip, bottom: 0)
                try await openKeyboard()
                let frame = try now()
                let keyboard = page.view.keyboardLayoutGuide.layoutFrame.minY
                let line = try XCTUnwrap(field.font).lineHeight
                let shown = field.convert(field.bounds, to: page.view)
                let button = page.sendButton.convert(page.sendButton.bounds, to: page.view)
                // Where all does not fit the strip gives way.
                let bars = frame.top
                XCTAssertEqual(bars, page.view.safeAreaInsets.top + (page.isTopShown ? strip : 0))
                let free = frame.composer.lowerBound - frame.top
                print(
                    String(
                        format:
                            "writing: 8 %@ text, strip %.0f, shown %d: %.0f pt above the keyboard, field %.0f (line %.0f), "
                            + "list %.0f, covered %d", name, strip,
                        page.isTopShown ? 1 : 0, keyboard - bars, shown.height, line, free,
                        room.controller.isCovered ? 1 : 0))
                XCTAssertGreaterThanOrEqual(shown.height, line + 16)
                XCTAssertGreaterThanOrEqual(shown.minY, bars, "the field lies under the bars")
                XCTAssertLessThanOrEqual(shown.maxY, keyboard)
                XCTAssertGreaterThanOrEqual(min(button.width, button.height), 44)
                XCTAssertTrue(page.view.bounds.contains(button))
                XCTAssertGreaterThanOrEqual(button.minY, bars)
                XCTAssertLessThanOrEqual(button.maxY, keyboard)
                let row = UIFontMetrics(forTextStyle: .body).scaledValue(
                    for: LayoutRules.row, compatibleWith: page.traitCollection)
                XCTAssertTrue(room.controller.isCovered == (free < row), "a strip of the list")
                XCTAssertEqual(list.isHidden, room.controller.isCovered)
                XCTAssertFalse(page.hideButton.isHidden)
                page.hideButton.sendActions(for: .primaryActionTriggered)
                try await waitUntil("no keyboard") { !self.isKeyboardUp }
                try await rest()
                XCTAssertFalse(field.isFirstResponder)
                XCTAssertTrue(page.isTopShown, "the strip stays away")
                XCTAssertTrue(page.hideButton.isHidden)
            }
            try await turn(.portrait)
        }
    }
}
