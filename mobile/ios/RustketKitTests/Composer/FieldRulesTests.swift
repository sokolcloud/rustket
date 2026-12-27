import Foundation
import XCTest

@testable import RustketKit

#if canImport(CoreGraphics)
    import CoreGraphics
#endif

final class FieldRulesTests: XCTestCase {
    private func height(_ content: CGFloat?, room: CGFloat) -> CGFloat {
        FieldRules.height(content: content, line: 20, edges: 16, room: room)
    }

    func testItGrowsToFiveLinesOrToItsShare() {
        XCTAssertEqual(height(36, room: 500), 36)
        XCTAssertEqual(height(76, room: 500), 76)
        XCTAssertEqual(height(400, room: 500), 116, "five lines")
        XCTAssertEqual(height(nil, room: 500), 116, "not measured")
        XCTAssertEqual(height(400, room: 200), 80, "two fifths of what is left")
        XCTAssertEqual(height(36, room: 200), 36)
    }

    func testOneWholeLineIsAlwaysShown() {
        for room in [CGFloat(60), 0, -40] {
            XCTAssertEqual(height(400, room: room), 36)
            XCTAssertEqual(height(0, room: room), 36)
        }
    }

    private let most = FieldRules.most

    private func full(_ text: String = "", but room: Int = 0) -> String {
        String(repeating: "a", count: most - room - text.utf16.count) + text
    }

    func testWhatGoesPastTheBoundIsCut() {
        XCTAssertNil(FieldRules.cut(full(), in: 0), "exactly full")
        XCTAssertEqual(FieldRules.cut(full() + "b", in: 0)?.utf16.count, most)
        XCTAssertNil(FieldRules.cut("bc", in: most - 2))
        XCTAssertEqual(FieldRules.cut("bcd", in: most - 2), "bc")
        XCTAssertEqual(FieldRules.cut("b", in: most), "", "no room at all")
        XCTAssertNil(FieldRules.cut("", in: most + 5))
    }

    func testAReplacementHasTheRoomOfWhatGoes() {
        XCTAssertNil(FieldRules.cut("want", replacing: 4, in: most))
        XCTAssertEqual(FieldRules.cut("wants", replacing: 4, in: most), "want")
        XCTAssertNil(FieldRules.cut("wants", replacing: 4, in: most - 1))
        // The app has written past the bound: only something longer is cut.
        XCTAssertNil(FieldRules.cut("want", replacing: 4, in: most + 100))
        XCTAssertEqual(FieldRules.cut("wants", replacing: 4, in: most + 100), "want")
        XCTAssertEqual(FieldRules.cut("b", in: most + 100), "")
    }

    private let whole = [
        ("a pair", "\u{1F600}"), ("a family", "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"),
        ("a flag", "\u{1F1F9}\u{1F1ED}"),
        ("the second flag", "\u{1F1F9}\u{1F1ED}\u{1F1F7}\u{1F1FA}"), ("a colour", "\u{1F44D}\u{1F3FD}"),
        ("an accent", "e\u{301}"), ("Thai", "\u{E17}\u{E35}\u{E48}"), ("Thai am", "\u{E19}\u{E49}\u{E33}"),
        ("jamo", "\u{1112}\u{1161}\u{11AB}"),
    ]

    func testNothingIsCutInTheMiddleOfACharacter() {
        for (name, text) in whole {
            let units = text.utf16.count
            let first = text.first.map { String($0).utf16.count } ?? 0
            XCTAssertNil(FieldRules.cut("b" + text, in: most - units - 1), name)
            for room in 1...units {
                let cut = FieldRules.cut("b" + text + "c", in: most - room)
                let left = room > first ? "b" + String(text.prefix(1)) : "b"
                XCTAssertEqual(cut.map { Array($0.utf16) }, Array(left.utf16), "\(name), room for \(room)")
            }
        }
    }

    /// `new` in place of the units `place` of `old`: the text then, and how much stands in front of the cursor.
    private func cut(_ new: String, _ old: String, at place: Range<Int>? = nil) -> [String]? {
        let place = place ?? old.utf16.count..<old.utf16.count
        // Not by NSString: on Linux it takes the whole character in which `place` begins.
        let units = Array(old.utf16)
        let now = String(decoding: units[..<place.lowerBound] + new.utf16 + units[place.upperBound...], as: UTF16.self)
        return FieldRules.cut(now, from: old, at: place).map { [$0.text, $0.end.map { String($0) } ?? "-"] }
    }

    func testAWordThatWasComposedIsCut() {
        XCTAssertNil(cut("word", full(but: 4)))
        XCTAssertTrue(cut("word", full(but: 2)) == [full("wo"), "\(most)"])
        XCTAssertTrue(cut("word", full()) == [full(), "\(most)"])
        // What the app has written past the bound stays.
        XCTAssertTrue(cut(".", full() + "more") == [full() + "more", "\(most + 4)"])
    }

    /// Its place is told, not guessed from the letters: these begin or end as what stands beside them.
    func testAWordLikeItsNeighbourIsCutAtItsOwnEnd() {
        let (front, back) = (full(but: 12) + ".", "ha ha ha ")
        let place = front.utf16.count
        XCTAssertTrue(cut("ha ha", front + back, at: place..<place) == [front + "ha" + back, "\(place + 2)"])
        XCTAssertTrue(cut("haha", full("ha", but: 1)) == [full("hah"), "\(most)"])
    }

    /// Neither half a character nor half a correction, and what stood there is not lost.
    func testWhatReplacesSomethingGoesInWholeOrNotAtAll() {
        for (old, new) in [
            ("dont", "don't"), ("teh", "tests"), ("\u{1F468}", "\u{1F468}\u{200D}\u{1F469}"), ("e", "e\u{301}"),
        ] {
            for past in [0, 10] {
                let text = String(repeating: "a", count: past) + full(old)
                let place = most + past - old.utf16.count..<most + past
                XCTAssertNil(cut(old, text, at: place))
                XCTAssertNil(cut("b", text, at: place), "something shorter")
                XCTAssertTrue(cut(new, text, at: place) == [text, "\(most + past)"], "\(old.count)")
            }
        }
    }

    /// Nobody knows where it came: nothing of it goes in.
    func testWhatCameFromNowhereDoesNotGoIn() {
        let old = full("some words", but: 2)
        let left = FieldRules.cut(old + "more", from: old, at: nil)
        XCTAssertTrue(left?.text == old)
        XCTAssertNil(left?.end)
        XCTAssertNil(FieldRules.cut(old + "mo", from: old, at: nil).map(\.text))
    }

    /// Whatever comes, wherever: what stood there stands there still, in front and behind, and it is not too long.
    func testNothingThatStoodThereIsLost() {
        var state: UInt64 = 7
        func number(_ below: Int) -> Int {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int((state >> 33) % UInt64(below))
        }
        let pieces = whole.map(\.1) + ["a", "a", "\u{301}", "\u{1100}", "\u{1161}", "\u{D55C}", "\u{200D}"]
        func some(_ count: Int) -> String { (0..<count).map { _ in pieces[number(pieces.count)] }.joined() }
        for _ in 0..<300 {
            let (front, chosen, back, new) = (some(number(4)), some(number(2)), some(number(4)), some(1 + number(4)))
            let length = most - number(8) + (number(3) == 0 ? 20 : 0)
            let fill = String(repeating: "x", count: length - (front + chosen + back).utf16.count)
            let old = fill + front + chosen + back
            let place = (fill + front).utf16.count..<(fill + front + chosen).utf16.count
            guard let left = cut(new, old, at: place)?[0] else { continue }
            XCTAssertLessThanOrEqual(left.utf16.count, max(most, length))
            guard !left.utf16.elementsEqual(old.utf16) else { continue }
            XCTAssertTrue(chosen.isEmpty)
            let came = left.utf16.dropFirst(place.lowerBound).dropLast(back.utf16.count)
            XCTAssertTrue(left.utf16.starts(with: (fill + front).utf16), "what stood in front")
            XCTAssertTrue(left.utf16.suffix(back.utf16.count).elementsEqual(back.utf16), "what stood behind")
            XCTAssertTrue(new.utf16.starts(with: came), "something else went in")
        }
    }

    func testBlank() {
        for text in ["", " ", "\n\n", " \t\u{A0}\u{3000}\n"] { XCTAssertTrue(FieldRules.isBlank(text)) }
        for text in ["a", " .\n", "\u{E01}"] { XCTAssertFalse(FieldRules.isBlank(text)) }
    }

    private func merged(_ write: String, _ told: String, _ now: String) -> String {
        FieldRules.merged(write: write, told: told, now: now)
    }

    func testAHeldWriteStandsInFrontOfWhatWasComposed() {
        XCTAssertEqual(merged("back", "", "word"), "backword")
        XCTAssertEqual(merged("back\nknown", "known", "known word"), "back\nknown word")
        // Composed in the middle of what was known.
        XCTAssertEqual(merged("back one two", "one two", "one new two"), "back one new two")
        // The word was deleted, or a part of the rest with it.
        XCTAssertEqual(merged("back known", "known", "known"), "back known")
        XCTAssertEqual(merged("back known", "known", "kn"), "back kn")
    }

    func testAHeldWriteThatHasDroppedWhatWasKnown() {
        XCTAssertEqual(merged("", "known", "known word"), " word")
        XCTAssertEqual(merged("other", "one two", "one new two"), "othernew ")
        XCTAssertEqual(merged("other", "known", "known"), "other")
    }

    /// An accent that belongs to the letter before it is a unit of its own here.
    func testNothingIsLostInsideOfACharacter() {
        XCTAssertEqual(
            Array(merged("e\u{301}x", "\u{301}x", "\u{301}xy").unicodeScalars), Array("e\u{301}xy".unicodeScalars))
        XCTAssertEqual(merged("back", "\u{1F600}", "\u{1F601}"), "back\u{1F601}")
    }

    func testTheCursorKeepsItsDistanceFromTheEnd() {
        XCTAssertEqual(FieldRules.selection(5..<5, length: 5, newLength: 9), 9..<9)
        XCTAssertEqual(FieldRules.selection(2..<4, length: 5, newLength: 9), 6..<8)
        XCTAssertEqual(FieldRules.selection(0..<1, length: 9, newLength: 3), 0..<0)
        XCTAssertEqual(FieldRules.selection(3..<9, length: 9, newLength: 0), 0..<0)
    }
}
