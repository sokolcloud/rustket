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

    // A word that is being composed when its field goes

    func testANewFieldGetsTheComposedWordToo() {
        for (before, whole) in [("", "にほんご"), ("one ", "one にほんご"), ("one  two", "one にほんご two")] {
            var text = ComposerText()
            text.fieldIsNew()
            let field = text.version
            _ = text.typed(before, base: field)
            XCTAssertFalse(text.typed(before, base: field, withWord: whole), "the text is what it was")
            XCTAssertTrue(text.text == before, "the merging goes by the text without it")
            text.fieldIsNew()
            XCTAssertTrue(text.text == whole)
            // It is an ordinary text now, and the field before it says nothing more.
            _ = text.typed(before, base: field, withWord: whole + "x")
            XCTAssertTrue(text.text == whole)
            text.fieldIsNew()
            XCTAssertTrue(text.text == whole)
        }
    }

    /// The refused text waits behind the word: it stands first.
    func testARefusedTextStandsBeforeTheComposedWord() {
        for isToldBefore in [true, false] {
            var text = ComposerText()
            text.fieldIsNew()
            let field = text.version
            _ = text.typed("first", base: field)
            XCTAssertNil(text.sent("first", base: field, mayGo: true))
            if isToldBefore { _ = text.typed("", base: field, withWord: "に") }
            text.comesBack("first")
            _ = text.typed("", base: field, withWord: "にほんご")
            XCTAssertTrue(text.text == "first")
            text.fieldIsNew()
            XCTAssertTrue(text.text == "first\nにほんご")
        }
    }

    func testAComposedWordIsForgottenOnceItHasEnded() {
        for (end, left) in [
            ("chosen", "one 日本語"), ("deleted", "one "), ("sent", ""), ("kept back", "one にほんご"),
            ("written", "back\none "), ("dropped", ""), ("dropped, and a key after it", ""),
        ] {
            var text = ComposerText()
            text.fieldIsNew()
            let field = text.version
            _ = text.typed("one ", base: field)
            _ = text.typed("one ", base: field, withWord: "one にほんご")
            switch end {
            case "chosen": _ = text.typed(left, base: field)
            case "deleted": _ = text.typed("one ", base: field)
            case "sent": _ = text.sent("one にほんご", base: field, mayGo: true)
            case "kept back": _ = text.sent("one にほんご", base: field, mayGo: false)
            case "written":
                text.comesBack("back")
                _ = text.typed("back\none ", base: text.version)
            case "dropped": text.clear()
            default:
                text.clear()
                _ = text.typed("one ", base: field, withWord: "one にほんごx")
            }
            XCTAssertTrue(text.text == left, end)
            text.fieldIsNew()
            XCTAssertTrue(text.text == left, "\(end), in another field")
        }
    }

    func testNothingIsPrinted() {
        var text = ComposerText()
        _ = text.typed("", base: 0, withWord: "secretsyllables")
        _ = text.typed("secretword", base: 0)
        _ = text.sent("secretword", base: 0, mayGo: false)
        _ = text.typed("secretword", base: text.version, withWord: "secretwordsecretsyllables")
        var dumped = ""
        dump(text, to: &dumped)
        for printed in [dumped, "\(text)", String(reflecting: text)] { XCTAssertFalse(printed.contains("secret")) }
    }
}
