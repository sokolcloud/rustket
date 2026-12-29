import XCTest

@testable import RustketKit

/// What may stay in the file of a room that may be encrypted, while its texts change hands.
final class WrittenTextsTests: XCTestCase {
    private func texts(_ draft: String?, _ messages: [Int: String] = [:]) -> KeptTexts {
        KeptTexts(
            user: "u1", drafts: draft.map { [Chat(rid: "r1"): .init(text: $0, at: 5)] } ?? [:],
            messages: messages.sorted { $0.key < $1.key }.map {
                .init(number: $0.key, chat: Chat(rid: "r1"), text: $0.value, at: 7)
            })
    }

    private func check(
        _ kept: WrittenTexts, _ draft: String?, _ messages: [Int: String] = [:], line: UInt = #line
    ) {
        XCTAssertTrue(kept.drafts[Chat(rid: "r1")]?.text == draft, "the draft", line: line)
        XCTAssertTrue(kept.messages.mapValues(\.text) == messages, "the messages", line: line)
    }

    func testATextGoesFromHandToHand() {
        var kept = WrittenTexts()
        kept.hold(texts("one"))
        kept.move(.took(chat: Chat(rid: "r1"), number: 3), after: 1)
        check(kept, nil, [3: "one"])
        XCTAssertEqual(kept.messages[3]?.number, 3)
        kept.move(.returned(number: 3, chat: Chat(rid: "r1")), after: 2)
        check(kept, "one")
        kept.move(.took(chat: Chat(rid: "r1"), number: 4), after: 3)
        kept.move(.ended(number: 4), after: 4)
        check(kept, nil)
    }

    /// Of a message and a draft behind it: both, or the one that was in the file.
    func testAMessageThatComesBackInFrontOfADraft() {
        let cases: [(KeptTexts, String?)] = [
            (texts("two", [3: "one"]), "one\ntwo"), (texts(nil, [3: "one"]), "one"), (texts("two"), "two"),
            (texts(nil), nil),
        ]
        for (texts, draft) in cases {
            var kept = WrittenTexts()
            kept.hold(texts)
            kept.move(.returned(number: 3, chat: Chat(rid: "r1")), after: 1)
            check(kept, draft)
        }
    }

    /// Nothing comes in by a move.
    func testATextThatWasNeverWrittenDoesNotEnter() {
        var kept = WrittenTexts()
        kept.move(.took(chat: Chat(rid: "r1"), number: 3), after: 1)
        check(kept, nil)
        kept.move(.returned(number: 3, chat: Chat(rid: "r1")), after: 1)
        check(kept, nil)
    }

    func testWhatGoesGoesAltogether() {
        for move in [WrittenTexts.Move.banned(rid: "r1", numbers: [3]), .forgotten] {
            var kept = WrittenTexts()
            kept.hold(texts("two", [3: "one"]))
            kept.move(move, after: 1)
            check(kept, nil)
        }
        var kept = WrittenTexts()
        kept.hold(texts("two", [3: "one"]))
        kept.move(.emptied(chat: Chat(rid: "r1"), text: true, keeps: []), after: 1)
        check(kept, nil, [3: "one"])
    }

    /// The bytes were taken before the text changed hands, and the disk answers after it.
    func testAMoveWhileAWriteIsUnderWay() {
        for (written, isBehind) in [(5, true), (6, false)] {
            var kept = WrittenTexts()
            kept.writeBegins()
            kept.move(.took(chat: Chat(rid: "r1"), number: 3), after: 5)
            kept.hold(isBehind ? texts("one") : texts("two", [3: "one"]), revision: written)
            // What was written after the move has it already: the draft is a new one.
            check(kept, isBehind ? nil : "two", [3: "one"])
        }
        // A person who has left meanwhile.
        var kept = WrittenTexts()
        kept.writeBegins()
        kept.move(.forgotten, after: 5)
        kept.hold(texts("one"), revision: 5)
        check(kept, nil)
    }

    func testNothingOfItIsPrinted() {
        var kept = WrittenTexts()
        kept.hold(texts("Walnuts"))
        var printed = "\(kept)" + String(reflecting: kept)
        dump(kept, to: &printed)
        XCTAssertFalse(printed.contains("Walnuts"))
    }
}
