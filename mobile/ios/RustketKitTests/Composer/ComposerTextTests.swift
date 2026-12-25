import XCTest

@testable import RustketKit

final class ComposerTextTests: XCTestCase {
    func testWhatStandsInTheFieldAfterARefusal() throws {
        let cases = try ComposerTable.read().back
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            var text = ComposerText()
            _ = text.typed(one.taken, base: 0)
            XCTAssertNil(text.sent(one.taken, base: 0, mayGo: true), one.name)
            XCTAssertTrue(text.text == "", one.name)
            _ = text.typed(one.typed, base: text.version)
            text.comesBack(one.taken)
            XCTAssertTrue(text.text == one.text, one.name)
        }
    }

    /// Android's `aKeyTypedOnATextTheSendTookNeverBringsItBack`.
    func testAKeyTypedOnATextTheSendTookNeverBringsItBack() {
        var text = ComposerText()
        _ = text.typed("burst1", base: 0)
        let field = text.version
        XCTAssertNil(text.sent("burst1", base: field, mayGo: true))
        // The field still tells of the sent text: only the new letter counts.
        XCTAssertTrue(text.typed("burst1b", base: field))
        XCTAssertTrue(text.text == "b")
        XCTAssertTrue(text.typed("burst1bc", base: field))
        XCTAssertTrue(text.text == "bc")
        // An edit within the sent text is dropped.
        XCTAssertFalse(text.typed("burst", base: field))
        XCTAssertTrue(text.text == "bc")
        XCTAssertTrue(text.typed("bcd", base: text.version))
        XCTAssertTrue(text.text == "bcd")
    }

    /// The field empties itself at the tap: what it tells of then was typed since, whatever it looks like.
    func testWhatIsTypedIntoTheEmptiedFieldStaysWhole() {
        var text = ComposerText()
        _ = text.typed("burst", base: 0)
        XCTAssertNil(text.sent("burst", base: 0, mayGo: true))
        for keys in ["b", "bu", "burst", "burst2", "burs", "x", ""] {
            _ = text.typed(keys, base: 0)
            XCTAssertTrue(text.text == keys)
        }
        // A sign that joins the last letter of what was sent.
        var other = ComposerText()
        XCTAssertNil(other.sent("e", base: 0, mayGo: true))
        _ = other.typed("e\u{301}", base: 0)
        XCTAssertTrue(other.text == "\u{301}")
    }

    func testAKeyBetweenARefusalAndTheWriteKeepsBoth() {
        var text = ComposerText()
        _ = text.typed("Hello", base: 0)
        XCTAssertNil(text.sent("Hello", base: 0, mayGo: true))
        let empty = text.version
        text.comesBack("Hello")
        let back = text.version
        XCTAssertTrue(text.typed("W", base: empty))
        XCTAssertTrue(text.text == "Hello\nW")
        XCTAssertGreaterThan(text.version, back, "the field has to be written again")
        // Whatever is done behind it.
        _ = text.typed("World", base: empty)
        XCTAssertTrue(text.text == "Hello\nWorld")
        _ = text.typed("", base: empty)
        XCTAssertTrue(text.text == "Hello")
        // Once it is in the field it is the person's.
        let written = text.version
        _ = text.typed("Hell", base: written)
        XCTAssertTrue(text.text == "Hell")
        XCTAssertEqual(text.version, written, "a key brings no write")
    }

    /// The field knows of neither the send nor the refusal.
    func testTwoWritesSinceTheBase() {
        for (told, shown) in [("ab", "a\nb"), ("b", "a\nb"), ("a", "a")] {
            var text = ComposerText()
            _ = text.typed("a", base: 0)
            XCTAssertNil(text.sent("a", base: 0, mayGo: true))
            text.comesBack("a")
            _ = text.typed(told, base: 0)
            XCTAssertTrue(text.text == shown, told)
        }
    }

    func testTwoTextsComeBackInTheirOrder() {
        var text = ComposerText()
        XCTAssertNil(text.sent("one", base: 0, mayGo: true))
        // The second may not go while the first is on its way.
        XCTAssertEqual(text.sent("two", base: text.version, mayGo: false), "two")
        let field = text.version - 1
        text.comesBack("one")
        XCTAssertTrue(text.text == "one\ntwo")
        _ = text.typed("three", base: field)
        XCTAssertTrue(text.text == "one\ntwo\nthree")
        // Sent whole, and back once more.
        let now = text.version
        _ = text.typed("one\ntwo\nthree!", base: now)
        XCTAssertNil(text.sent("one\ntwo\nthree!", base: now, mayGo: true))
        text.comesBack("one\ntwo\nthree!")
        XCTAssertTrue(text.text == "one\ntwo\nthree!")
    }

    func testATextNobodyHasSeenDoesNotGoOut() {
        var text = ComposerText()
        XCTAssertNil(text.sent("Hello", base: 0, mayGo: true))
        let empty = text.version
        text.comesBack("Hello")
        let whole = text.sent("World", base: empty, mayGo: true)
        XCTAssertTrue(whole == "Hello\nWorld")
        XCTAssertTrue(text.text == "Hello\nWorld")
        // The field is empty again and knows nothing of it yet.
        _ = text.typed("!", base: empty)
        XCTAssertTrue(text.text == "Hello\nWorld\n!")
        XCTAssertNil(text.sent("Hello\nWorld\n!", base: text.version, mayGo: true))
        XCTAssertTrue(text.text == "")
    }

    func testANewFieldGetsTheTextAndTakesNothingOfIt() {
        var text = ComposerText()
        // Typed without a write by the app: the version of both fields is 0.
        _ = text.typed("draft", base: 0)
        text.fieldIsNew()
        XCTAssertTrue(text.text == "draft")
        XCTAssertGreaterThan(text.version, 0)
        _ = text.typed("x", base: 0)
        XCTAssertTrue(text.text == "draft\nx")
    }

    /// "hello", Back, the room opened again while the old page slides away, and the keyboard corrects the old field.
    func testAnOlderFieldCountsNoMore() {
        var text = ComposerText()
        text.fieldIsNew()
        let old = text.version
        _ = text.typed("hello", base: old)
        text.fieldIsNew()
        let new = text.version
        XCTAssertFalse(text.typed("hello!", base: old))
        XCTAssertTrue(text.text == "hello")
        XCTAssertTrue(text.sent("hello!", base: old, mayGo: true) == "hello", "nothing goes out")
        XCTAssertTrue(text.text == "hello")
        XCTAssertEqual(text.version, new, "the new field is not written")
        XCTAssertTrue(text.typed("hello you", base: new))
        XCTAssertNil(text.sent("hello you", base: new, mayGo: true))
        XCTAssertFalse(text.typed("hello?", base: old))
        XCTAssertTrue(text.text.isEmpty)
    }

    func testNothingIsPrinted() {
        var text = ComposerText()
        _ = text.typed("secretword", base: 0)
        _ = text.sent("secretword", base: 0, mayGo: false)
        var dumped = ""
        dump(text, to: &dumped)
        for printed in [dumped, "\(text)", String(reflecting: text)] { XCTAssertFalse(printed.contains("secret")) }
    }
}
