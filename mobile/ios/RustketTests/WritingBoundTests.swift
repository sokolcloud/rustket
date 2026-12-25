import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// How much the field holds, and how long the main thread stands still for it. No text stands in a failure.
final class WritingBoundTests: WritingFieldCase {
    private static let most = FieldRules.most
    private var cuts = 0

    /// With a field that has room for so many units.
    private func openFull(but room: Int) async throws -> Owner {
        let owner = try await openField()
        field.wasCut = { [unowned self] in cuts += 1 }
        fill(owner, but: room)
        return owner
    }

    private func fill(_ owner: Owner, but room: Int) {
        owner.write(String(repeating: "x", count: Self.most - room))
        cuts = 0
    }

    private var length: Int { field.textStorage.length }
    private func ends(_ with: String) -> Bool { field.text.hasSuffix("x" + with) }

    private func check(_ owner: Owner, _ end: String, length: Int, cuts: Int, line: UInt = #line) {
        XCTAssertEqual(self.length, length, line: line)
        XCTAssertTrue(ends(end), "another end", line: line)
        XCTAssertTrue(owner.text == field.text, "the owner knows another text", line: line)
        XCTAssertEqual(self.cuts, cuts, "told", line: line)
    }

    /// Undoes, or does again, all there is; from the main queue, where an exception of the system is told as one.
    private func all(_ can: @escaping (UndoManager) -> Bool, _ step: @escaping (UndoManager) -> Void) async throws {
        let undo = try XCTUnwrap(field.undoManager)
        await withCheckedContinuation { done in
            DispatchQueue.main.async {
                while can(undo) { step(undo) }
                done.resume()
            }
        }
    }

    // 7

    private func text(_ unit: String, _ count: Int) -> String {
        String(String(repeating: unit, count: count / unit.utf16.count + 1).utf16.prefix(count))!
    }

    private func milliseconds(_ times: [Double]) -> String {
        times.map { String(format: "%.0f", $0 * 1000) }.joined(separator: " ")
    }

    /// The numbers are to be read: in the trial it was up to 120 ms. A slower machine, as GitHub's, only may not hang.
    func testPastesOfEverySize() async throws {
        let owner = try await openField()
        for (count, most) in [(5001, 1.0), (Self.most, 1), (100_000, 1), (1_000_000, 4)] {
            for (name, unit) in [
                ("lines", "some words of a line ที่นี่ 你好\n"), ("one line", "some words "), ("one word", "x"),
            ] {
                let text = text(unit, count)
                let taken = FieldRules.cut(text, in: 0) ?? text
                cuts = 0
                field.wasCut = { [unowned self] in cuts += 1 }
                let time = try await hang {
                    self.paste(NSItemProvider(object: text as NSString))
                    try await waitUntil("the paste") { !self.field.text.isEmpty }
                    try await self.rest()
                }
                print("writing: 7 \(count) units, \(name): \(length) went in, paste \(milliseconds([time])) ms")
                XCTAssertEqual(cuts, count > Self.most ? 1 : 0, "cut in silence")
                XCTAssertTrue(field.text == taken, "\(name), \(count): another text")
                XCTAssertTrue(owner.text == taken)
                XCTAssertEqual(cursorFromEnd, 0)
                XCTAssertLessThanOrEqual(time, most, "\(name), \(count): the paste")
                field.send()
                XCTAssertTrue(owner.sent.last == taken)
            }
        }
    }

    /// The bound was taken from these numbers: on the Mac of the trial a key took 61 ms at most, with 32,000 units 80.
    func testAFullFieldAnswers() async throws {
        let owner = try await openField()
        let count = Self.most
        for (name, unit) in [("one line", "some words "), ("one word", "x")] {
            // Room for two keys.
            let text = text(unit, count - 2)
            var times: [[Double]] = Array(repeating: [], count: 5)
            for _ in 1...7 {
                times[0].append(
                    try await hang {
                        self.paste(NSItemProvider(object: text as NSString))
                        try await waitUntil("the paste") { !self.field.text.isEmpty }
                        try await self.rest()
                    })
                times[1].append(try await hang { self.key("a") })
                field.selectedRange = NSRange(location: count / 2, length: 0)
                try await frames(10)
                times[2].append(try await hang { self.key("a") })
                XCTAssertEqual(length, count)
                times[3].append(try await hang { owner.putInFront("back ") })
                times[4].append(try await hang { self.field.send() })
                XCTAssertEqual(owner.sent.last?.utf16.count, count + 5)
            }
            for (what, times) in zip(["paste", "key at the end", "key in the middle", "write", "send"], times) {
                print("writing: 7 full \(count), \(name), \(what): \(milliseconds(times)) ms")
                XCTAssertLessThanOrEqual(times.max() ?? 2, 1, "\(count), \(name): \(what)")
            }
        }
    }

    // What goes past the bound

    func testTwoPastes() async throws {
        let owner = try await openField()
        field.wasCut = { [unowned self] in cuts += 1 }
        paste(NSItemProvider(object: text("x", Self.most - 10) as NSString))
        try await waitUntil("the first paste") { self.length > 0 }
        XCTAssertEqual(cuts, 0)
        paste(NSItemProvider(object: "123456789\u{1F600}and more" as NSString))
        try await waitUntil("the second paste") { self.cuts > 0 }
        try await frames(10)
        XCTAssertLessThanOrEqual(length, Self.most)
        XCTAssertGreaterThanOrEqual(length, Self.most - 1)
        XCTAssertFalse(field.text.contains("\u{1F600}"))
        XCTAssertTrue(field.text.contains("x"))
        XCTAssertTrue(owner.text == field.text)
        XCTAssertEqual(cuts, 1)
        XCTAssertEqual(cursorFromEnd, 0)
        // Undone and done again, it is the text that was there.
        let full: String = field.text
        for _ in 1...2 {
            XCTAssertTrue(field.undoManager?.canUndo == true)
            try await all(\.canUndo) { $0.undo() }
            XCTAssertLessThan(length, Self.most - 5, "nothing was undone")
            XCTAssertTrue(field.text.allSatisfy { $0 == "x" })
            try await all(\.canRedo) { $0.redo() }
            XCTAssertTrue(field.text == full, "another text after undo and redo")
        }
        XCTAssertTrue(owner.text == field.text)
        XCTAssertEqual(cuts, 1)
    }

    func testAPasteOverWhatIsChosen() async throws {
        let owner = try await openFull(but: 0)
        field.selectedRange = NSRange(location: 100, length: 3)
        paste(NSItemProvider(object: "123456" as NSString))
        try await waitUntil("the paste") { self.cuts > 0 }
        try await frames(10)
        check(owner, "x", length: Self.most, cuts: 1)
        XCTAssertTrue(field.text.contains("x123x"))
        XCTAssertEqual(field.selectedRange, NSRange(location: 103, length: 0))
    }

    func testKeysAtTheBound() async throws {
        let owner = try await openFull(but: 2)
        for letter in ["a", "b"] { key(letter) }
        check(owner, "ab", length: Self.most, cuts: 0)
        key("c")
        check(owner, "ab", length: Self.most, cuts: 1)
        // It never went in: what was typed before can still be undone.
        XCTAssertEqual(field.undoManager?.canUndo, true)
        // Something chosen gives its room; the cursor stays where one types.
        field.selectedRange = NSRange(location: Self.most - 1, length: 1)
        key("d")
        check(owner, "ad", length: Self.most, cuts: 1)
        field.selectedRange = NSRange(location: Self.most - 1, length: 1)
        key("\u{1F600}")
        check(owner, "ad", length: Self.most, cuts: 2)
        field.deleteBackward()
        check(owner, "a", length: Self.most - 1, cuts: 2)
        key("e")
        check(owner, "ae", length: Self.most, cuts: 2)
        field.send()
        XCTAssertEqual(owner.sent.last?.utf16.count, Self.most)
        XCTAssertEqual(length, 0)
    }

    func testACorrectionAtTheBoundLosesNoWord() async throws {
        let owner = try await openFull(but: 5)
        for letter in " dont" { key(String(letter)) }
        correct("dont", to: "don't")
        check(owner, " dont", length: Self.most, cuts: 1)
        correct("dont", to: "want")
        check(owner, " want", length: Self.most, cuts: 1)
        field.deleteBackward()
        correct("wan", to: "wand")
        check(owner, " wand", length: Self.most, cuts: 1)
    }

    func testAComposedWordAtTheBound() async throws {
        let owner = try await openFull(but: 0)
        for (name, letters, word) in Self.words {
            for isFull in [true, false] {
                let room = isFull ? 0 : 1
                fill(owner, but: room)
                let known = owner.text
                mark(String(letters.prefix(1)))
                mark(letters)
                XCTAssertEqual(length, Self.most - room + letters.utf16.count, "\(name): changed while composed")
                XCTAssertEqual(cuts, 0, name)
                field.insertText(word)
                try await frames(5)
                let left = FieldRules.cut(word, in: Self.most - room) ?? word
                XCTAssertTrue(field.text == known + left, "\(name): another text")
                XCTAssertTrue(owner.text == field.text, "\(name): the owner knows another")
                XCTAssertEqual(cuts, 1, name)
                XCTAssertEqual(cursorFromEnd, 0, name)
                XCTAssertNil(field.markedTextRange, name)
                XCTAssertEqual(field.undoManager?.canUndo, false, "\(name): what was cut can come back")
            }
        }
    }

    /// In a text that the app has written past the bound too: the chosen word, or the new one, and never neither.
    func testAComposedWordInPlaceOfAChosenOne() async throws {
        let owner = try await openField()
        field.wasCut = { [unowned self] in cuts += 1 }
        for (name, letters, _) in Self.words {
            // With room for one more a part of the new word would go in.
            for (length, isBehind) in [(Self.most - 1, false), (Self.most + 10, false), (Self.most + 10, true)] {
                for (new, isWhole) in [("字", true), ("two", true), ("字二三四五", false)] {
                    let place = "\(name), \(length), behind \(isBehind), \(new.count) signs"
                    let end = isBehind ? " end" : ""
                    let front = String(repeating: "x", count: length - 3 - end.count)
                    owner.write(front + "two" + end)
                    cuts = 0
                    field.selectedRange = NSRange(location: front.count, length: 3)
                    mark(String(letters.prefix(1)))
                    mark(letters)
                    field.insertText(new)
                    try await frames(5)
                    XCTAssertTrue(field.text == front + (isWhole ? new : "two") + end, "\(place): another text")
                    XCTAssertTrue(owner.text == field.text, "\(place): the owner knows another")
                    XCTAssertEqual(cuts, isWhole ? 0 : 1, place)
                    XCTAssertEqual(cursorFromEnd, end.count, place)
                }
            }
        }
    }

    /// Japanese has the cursor inside of what is composed: what goes in is its beginning all the same.
    func testAComposedWordWithTheCursorInside() async throws {
        let owner = try await openField()
        field.wasCut = { [unowned self] in cuts += 1 }
        for (known, word, left) in [("か", "さか", "さ"), ("\u{1F600}", "にほんご", "に")] {
            for end in ["", " end"] {
                for cursor in 0...word.utf16.count {
                    let front = String(repeating: "x", count: Self.most - 1 - (known + end).utf16.count) + known
                    owner.write(front + end)
                    cuts = 0
                    field.selectedRange = NSRange(location: front.utf16.count, length: 0)
                    field.setMarkedText(word, selectedRange: NSRange(location: cursor, length: 0))
                    field.unmarkText()
                    try await frames(3)
                    let place = "\(known.utf16.count) units before, \(end.count) behind, the cursor at \(cursor)"
                    XCTAssertTrue(field.text == front + left + end, "\(place): another text")
                    XCTAssertTrue(owner.text == field.text, "\(place): the owner knows another")
                    XCTAssertEqual(cursorFromEnd, end.count, place)
                    XCTAssertEqual(cuts, 1, place)
                }
            }
        }
    }

    func testAPasteWhileAWordIsComposed() async throws {
        let owner = try await openFull(but: 5)
        mark("ni")
        paste(NSItemProvider(object: "1234567" as NSString))
        try await waitUntil("the paste") { self.cuts > 0 }
        try await frames(10)
        check(owner, "12345", length: Self.most, cuts: 1)
    }

    /// The end of a word is not left out of a message in silence.
    func testASendThatWouldCutAWord() async throws {
        let owner = try await openFull(but: 1)
        mark("nihao")
        field.send()
        check(owner, "n", length: Self.most, cuts: 1)
        XCTAssertEqual(owner.sent.count, 0)
        field.send()
        XCTAssertTrue(owner.sent.last?.hasSuffix("xn") == true)
        XCTAssertEqual(length, 0)
    }

    func testAWriteIsNeverCut() async throws {
        let owner = try await openFull(but: 0)
        owner.putInFront("0123456789")
        check(owner, "", length: Self.most + 10, cuts: 0)
        key("a")
        paste(NSItemProvider(object: "more" as NSString))
        try await waitUntil("the paste") { self.cuts > 1 }
        check(owner, "", length: Self.most + 10, cuts: 2)
        // Shorter always goes, also while it is past the bound.
        field.selectedRange = NSRange(location: Self.most + 4, length: 6)
        key("abc")
        check(owner, "abc", length: Self.most + 7, cuts: 2)
        // What was taken away and is undone stood there.
        field.selectedRange = NSRange(location: Self.most, length: 4)
        key("")
        field.deleteBackward()
        try await frames(5)
        try await all(\.canUndo) { $0.undo() }
        XCTAssertEqual(length, Self.most + 10)
        XCTAssertEqual(cuts, 2)
        field.selectedRange = NSRange(location: 0, length: 11)
        field.deleteBackward()
        field.selectedRange = NSRange(location: length, length: 0)
        key("z")
        check(owner, "z", length: Self.most, cuts: 2)
        // One that has waited behind a word comes whole, and the word stays as far as it had room.
        field.deleteBackward()
        mark("nihao")
        owner.putInFront("back ")
        field.insertText("你好")
        try await waitUntil("the write") { !self.field.isHolding }
        check(owner, "你", length: Self.most + 5, cuts: 3)
        XCTAssertTrue(field.text.hasPrefix("back "))
    }
}
