import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class FieldLinkTests: XCTestCase {
    /// What a field was told to show, in order.
    private final class Writes {
        var all: [(text: String, version: UInt64)] = []
        var last: String? { all.last?.text }
    }

    private func link(_ model: ComposerModel) -> (link: FieldLink, writes: Writes) {
        let writes = Writes()
        return (FieldLink(model) { [writes] in writes.all.append(($0, $1)) }, writes)
    }

    private func composer(_ out: FakeOut) -> ComposerModel {
        let model = ComposerModel(log: { _ in })
        model.open(out)
        return model
    }

    func testANewFieldGetsTheTextAtOnce() async {
        let model = ComposerModel(log: { _ in })
        model.typed("hello", base: 0)
        let (_, writes) = link(model)
        XCTAssertEqual(writes.all.count, 1)
        XCTAssertTrue(writes.last == "hello")
        XCTAssertGreaterThan(writes.all[0].version, 0)
    }

    /// Whatever has changed the text, the field knows it before anything else can happen.
    func testWhatComesBackIsWrittenInItsTurn() async throws {
        let out = FakeOut()
        let model = composer(out)
        let gate = Gate()
        out.room.onSend { _ in
            await gate.pass()
            throw FfiError.MessageTooLong(max: 5000)
        }
        let (link, writes) = link(model)
        func base() -> UInt64 { writes.all.last?.version ?? 0 }
        link.typed("hello", base: base())
        link.sent("hello", base: base())
        XCTAssertTrue(writes.last == "")
        XCTAssertEqual(base(), model.version)
        // Nothing goes out meanwhile: the field gets it again, before `sent` returns.
        link.typed("more", base: base())
        link.sent("more", base: base())
        XCTAssertTrue(writes.last == "more")
        XCTAssertEqual(base(), model.version)
        let before = writes.all.count
        gate.open()
        try await waitUntil("the refusal") { model.failures == 1 }
        XCTAssertGreaterThan(writes.all.count, before)
        XCTAssertTrue(writes.last == "hello\nmore")
        XCTAssertEqual(base(), model.version)
        model.drop()
        XCTAssertTrue(writes.last == "", "a text that nobody may see any more")
    }

    func testOnlyTheNewerOfTwoFieldsCounts() async {
        let out = FakeOut()
        let model = composer(out)
        let old = link(model)
        old.link.typed("hello", base: old.writes.all[0].version)
        let new = link(model)
        XCTAssertTrue(new.writes.last == "hello")
        let count = old.writes.all.count
        // Also with 0, the version of a field that was never written.
        for base in [0, old.writes.all[0].version, model.version] {
            old.link.typed("other", base: base)
            old.link.sent("other", base: base)
        }
        XCTAssertTrue(model.text == "hello")
        XCTAssertEqual(out.room.texts.count, 0)
        XCTAssertEqual(model.state, .ready)
        new.link.typed("hello you", base: model.version)
        XCTAssertTrue(model.text == "hello you")
        XCTAssertEqual(old.writes.all.count, count, "the old field is written to")
    }

    func testTheComposedWordOfTheNewestFieldGoesOn() async {
        let model = ComposerModel(log: { _ in })
        let old = link(model)
        old.link.typed("one ", base: model.version)
        let version = model.version
        old.link.typed("one ", base: version, withWord: "one にほんご")
        XCTAssertEqual(model.version, version, "written into a word")
        let new = link(model)
        XCTAssertTrue(new.writes.last == "one にほんご")
        old.link.typed("one ", base: model.version, withWord: "one にほんごx")
        old.link.ends()
        XCTAssertTrue(link(model).writes.last == "one にほんご", "an older field has said something")
    }

    /// No other field comes, as on the way back to the list.
    func testAFieldThatEndsLeavesItsWord() async {
        let model = ComposerModel(log: { _ in })
        let (link, _) = link(model)
        link.typed("one ", base: model.version, withWord: "one にほんご")
        XCTAssertTrue(model.text == "one ")
        link.ends()
        XCTAssertTrue(model.text == "one にほんご")
        link.typed("other", base: model.version)
        XCTAssertTrue(model.text == "one にほんご", "it is still listened to")
    }

    func testTheSameRefusalTwiceIsCountedTwice() async throws {
        let out = FakeOut()
        let model = composer(out)
        out.room.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        for number in 1...2 {
            model.send("hello", base: model.version)
            try await waitUntil("refusal \(number)") { model.failures == number }
            XCTAssertEqual(model.error, L10n.room_composer_too_long(count: 5000))
        }
    }

    func testNothingIsPrinted() async {
        let model = ComposerModel(log: { _ in })
        model.typed("hello", base: 0)
        let (link, _) = link(model)
        var printed = ""
        dump(link, to: &printed)
        XCTAssertFalse((printed + String(reflecting: link)).contains("hello"))
    }
}
