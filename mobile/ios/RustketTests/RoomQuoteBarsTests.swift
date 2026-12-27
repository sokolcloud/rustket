import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The bars on a room's page: which quotes they show, what goes out with them, and where VoiceOver goes. No failure
/// names a text.
final class RoomQuoteBarsTests: RoomReadingTestCase {
    private final class Hand {
        var now = ContinuousClock.now
    }

    private let hand = Hand()
    private var page: WritingController { stage.page! }
    private var field: MessageField { page.field }
    private var area: HostedLine { page.composer.line }
    private var model: RoomModel { stage.model! }
    private var composer: ComposerModel { model.writing.composer }

    override func tearDown() async throws {
        Say.told = nil
        stage?.page?.field.resignFirstResponder()
        try await super.tearDown()
    }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func label(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }

    private func tapSend() { page.sendButton.sendActions(for: .primaryActionTriggered) }

    private func settle() async throws { try await Task.sleep(for: .milliseconds(200)) }

    private var isKeyboardUp: Bool {
        page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
    }

    private var shown: [String] { page.composer.value.quotes.map(\.id) }

    private func begin(
        _ timeline: TimelineSnapshot? = nil, _ size: UIContentSizeCategory = .large
    ) async throws {
        try await open(timeline ?? Records.timeline(rows(0..<30)), size)
        area.now = { [hand] in hand.now }
    }

    /// Chooses them, and waits for their bars.
    private func quote(_ numbers: Int...) async throws {
        for number in numbers { XCTAssertEqual(model.quote("\(number)"), .added) }
        try await waitForBars()
    }

    private func waitForBars(line: UInt = #line) async throws {
        try await waitUntil("the bars", line: line) { self.shown == self.composer.quotes.map(\.id) }
    }

    /// Taps the button of this bar, from 1 on.
    private func remove(_ number: Int) throws {
        try XCTUnwrap(area.bars.dropFirst(number - 1).first).button.sendActions(for: .primaryActionTriggered)
    }

    private func pass() { hand.now += QuestionGate.delay }

    // What they show

    func testABarHasNameAndBeginningOfItsMessage() async throws {
        try await begin()
        try await quote(29)
        let bar = try XCTUnwrap(page.composer.value.quotes.first)
        XCTAssertEqual(bar.title, label(L10n.room_composer_quoting(user: "Leo")))
        XCTAssertTrue(bar.excerpt?.hasPrefix("29 some words") == true)
        XCTAssertEqual(bar.remove, label(L10n.mobile_composer_remove_quote(user: "Leo")))
        XCTAssertFalse(page.sendButton.isEnabled, "a quote alone goes out")
    }

    /// After a new start, until the row is there.
    func testABarWithoutWordsHasItsTime() async throws {
        try await begin(Records.timeline(rows(0..<30), more: true, from: 0))
        composer.restore(Written(text: "", quotes: [Quote(id: "before", atMs: 0, words: nil)]))
        try await waitForBars()
        let bar = try XCTUnwrap(page.composer.value.quotes.first)
        let name = label(model.name(of: composer.quotes[0]))
        XCTAssertEqual(bar.title, name)
        XCTAssertNil(bar.excerpt)
        let quote = label(L10n.mobile_room_quote_at(time: "|")).split(separator: "|")[0]
        XCTAssertTrue(name.hasPrefix(quote) && name.count > quote.count)
        let time = String(name.dropFirst(quote.count))
        XCTAssertEqual(bar.remove, label(L10n.mobile_composer_remove_quote(user: time)))
    }

    /// They go with the field and are back with it.
    func testBarsGoWithTheField() async throws {
        try await begin()
        field.insertText("so and so")
        try await quote(29, 28)
        let timeline = Records.timeline(rows(0..<30))
        for header in [
            Records.header(send: .readOnly), Records.header(encrypted: true),
            Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)),
        ] {
            try room.publish(timeline.with(header: header))
            try await waitUntil("no field") { !self.field.isEditable }
            XCTAssertEqual(shown, [])
            XCTAssertNil(part("composer.quote.1"))
            XCTAssertEqual(composer.quotes.map(\.id), ["29", "28"])
            try room.publish(timeline.with(header: Records.header()))
            try await waitUntil("the field") { self.field.isEditable }
            try await waitUntil("the bars") { self.shown == ["29", "28"] }
            XCTAssertNotNil(part("composer.quote.2"))
            XCTAssertTrue(field.text == "so and so")
        }
    }

    // The buttons

    func testTwoQuickTapsRemoveOne() async throws {
        try await begin()
        try await quote(29, 28, 27)
        try remove(1)
        // Before the page has heard of it, and after.
        try remove(2)
        try await waitForBars()
        try remove(1)
        try await settle()
        XCTAssertEqual(composer.quotes.map(\.id), ["28", "27"])
        hand.now += QuestionGate.delay - .milliseconds(1)
        try remove(1)
        XCTAssertEqual(composer.quotes.count, 2)
        hand.now += .milliseconds(1)
        try remove(1)
        XCTAssertEqual(composer.quotes.map(\.id), ["27"])
    }

    /// "Retry" and "Discard" come under the finger with the lines that move.
    func testNoButtonOfAMessageRightAfterABarMovedTheLines() async throws {
        let failed = Records.message(
            "30", at: 30_000, body: RowRecords.plain("words"), mine: true,
            delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)))
        let ways: [(String, @MainActor () async throws -> Void)] = [
            ("a choice", { try await self.quote(28) }),
            ("a removal", { try self.remove(1) }),
        ]
        try await begin(Records.timeline(rows(0..<30) + [failed]))
        var done = 0
        let acts = controller.drawing.acts
        acts.now = { [hand] in hand.now }
        acts.retry = { _ in done += 1 }
        func retry() throws {
            let row = try XCTUnwrap(Ear.elements(list).last { $0.id == "row.30" })
            try XCTUnwrap(row.actions.first { $0.name != label(L10n.room_timeline_discard) }).act()
        }
        try await quote(29)
        for (number, (what, act)) in ways.enumerated() {
            pass()
            try await act()
            try retry()
            XCTAssertEqual(done, number, what)
            pass()
            try retry()
            XCTAssertEqual(done, number + 1, what)
        }
    }

    /// To the next bar, else the one before, else the line, else "Send". Never to the field.
    func testWhereVoiceOverGoesAfterARemoval() async throws {
        let locked = Records.message("30", at: 30_000, body: .encrypted(reason: .locked))
        for hasLine in [true, false] {
            try await begin(Records.timeline(rows(0..<30) + (hasLine ? [locked] : [])))
            try await quote(29, 28, 27)
            var heard: [UIView] = []
            Say.heard = { heard.append($0) }
            for (number, id) in [(2, "27"), (2, "29")] {
                pass()
                try remove(number)
                try await waitUntil("told") { !heard.isEmpty }
                XCTAssertTrue(heard.count == 1 && heard.first === area.bars.first { $0.value.id == id }?.words)
                heard = []
            }
            pass()
            try remove(1)
            try await waitUntil("told") { !heard.isEmpty }
            let last = hasLine ? area.line : page.sendButton
            XCTAssertTrue(heard.count == 1 && heard.first === last, "line \(hasLine)")
            XCTAssertEqual(part("composer.line") != nil, hasLine)
            try await settle()
            XCTAssertEqual(heard.count, 1)
            XCTAssertFalse(field.isFirstResponder)
            try await stage.close()
            stage = nil
        }
    }

    func testAChoiceIsSaidOnce() async throws {
        try await begin()
        var told: [String] = []
        Say.told = { told.append($0) }
        Say.said = { told.append(self.label($0)) }
        let words = label(L10n.room_composer_quoting(user: "Leo"))
        try await quote(29)
        try await waitUntil("said") { !told.isEmpty }
        XCTAssertEqual(model.quote("29"), .there)
        try await waitUntil("said again") { told.count >= 2 }
        try await settle()
        XCTAssertEqual(told, [words, words])
        XCTAssertFalse(isKeyboardUp || field.isFirstResponder)
    }

    /// Chosen when it is out of sight.
    func testABarThatIsChosenAgainComesIntoSight() async throws {
        try await begin()
        try await quote(29, 28, 27, 26, 25)
        XCTAssertGreaterThan(area.contentOffset.y, 0, "the last one is not in sight")
        XCTAssertEqual(model.quote("29"), .there)
        try await waitUntil("the first one") { self.area.contentOffset.y == 0 }
        XCTAssertEqual(shown.count, 5)
    }

    // What goes out

    func testAllBarsGoOutInTheirOrder() async throws {
        try await begin()
        field.insertText("hello")
        try await quote(29, 27, 28, 25, 26)
        XCTAssertGreaterThan(area.contentSize.height, area.bounds.height)
        tapSend()
        try await waitUntil("sent") { self.room.quotes.count == 1 }
        XCTAssertEqual(room.quotes, [["29", "27", "28", "25", "26"]])
        try await waitUntil("no bars") { self.shown.isEmpty }
        XCTAssertNil(part("composer.quote.1"))
        XCTAssertTrue(field.text == "")
    }

    /// Beside others that fill the area, a new bar makes nothing higher.
    func testABarThatChangesNoHeightGoesOutToo() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityMedium] {
            try await begin(nil, size)
            field.insertText("hello")
            try await quote(29, 26, 27)
            let height = page.composer.fitted
            try await quote(28)
            XCTAssertEqual(page.composer.fitted, height)
            tapSend()
            try await waitUntil("sent") { self.room.quotes == [["29", "26", "27", "28"]] }
            try await stage.close()
            stage = nil
        }
    }

    /// In the turn of the tap the model has one that the page does not show yet.
    func testNothingGoesOutThatWasNotOnThePage() async throws {
        try await begin()
        field.insertText("hello")
        try await quote(29)
        XCTAssertEqual(model.quote("28"), .added)
        XCTAssertEqual(page.composer.seenQuotes, ["29"])
        tapSend()
        XCTAssertTrue(field.text == "hello")
        try await waitForBars()
        XCTAssertEqual(room.quotes, [])
        tapSend()
        try await waitUntil("sent") { self.room.quotes == [["29", "28"]] }
    }

    /// Of the largest text on a turned phone the row leaves no room over the keyboard, and the bar was never seen: the
    /// keyboard goes for it, and the next tap sends.
    func testABarThatNeverHadRoom() async throws {
        try await begin(nil, .accessibilityExtraExtraExtraLarge)
        try await stage.turn(.landscapeRight)
        try await stage.openKeyboard()
        field.insertText("hello")
        XCTAssertEqual(model.quote("29"), .added)
        try await waitForBars()
        XCTAssertTrue(area.isHidden)
        XCTAssertEqual(page.composer.seenQuotes, [])
        tapSend()
        XCTAssertTrue(field.text == "hello")
        try await waitUntil("no keyboard") { !self.isKeyboardUp }
        try await waitUntil("the bar") { self.page.composer.seenQuotes == ["29"] }
        XCTAssertEqual(room.quotes, [])
        // Seen once it may be covered again.
        try await stage.openKeyboard()
        XCTAssertTrue(area.isHidden)
        tapSend()
        try await waitUntil("sent") { self.room.quotes == [["29"]] }
    }

    // An error

    /// The keyboard goes for the reason, once, as without a quote; and the bar is back with it.
    func testAnErrorOverABarClosesTheKeyboard() async throws {
        try await begin(nil, .accessibilityExtraExtraExtraLarge)
        try await quote(29)
        try await stage.turn(.landscapeRight)
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        try await stage.openKeyboard()
        field.insertText("hello")
        tapSend()
        try await waitUntil("the refusal") { self.composer.failures == 1 }
        try await waitUntil("no keyboard") { !self.isKeyboardUp }
        try await waitUntil("why") { self.part("composer.line") != nil }
        XCTAssertTrue(page.place.lineFits)
        XCTAssertEqual(area.contentOffset.y, 0)
        XCTAssertEqual(shown, ["29"])
        XCTAssertTrue(field.text == "hello")
        try await stage.openKeyboard()
        XCTAssertFalse(page.place.lineFits)
        try await settle()
        XCTAssertTrue(field.isFirstResponder, "closed again for the same error")
    }

    /// At the usual size there is room for both, and the keyboard stays.
    func testAnErrorOverBarsKeepsTheKeyboard() async throws {
        try await begin()
        try await stage.openKeyboard()
        field.insertText("hello")
        try await quote(29, 28, 27, 26)
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        tapSend()
        try await waitUntil("why") { self.part("composer.line") != nil }
        try await waitForBars()
        XCTAssertEqual(shown.count, 4)
        XCTAssertTrue(page.place.lineFits)
        XCTAssertEqual(area.contentOffset.y, 0)
        try await settle()
        XCTAssertTrue(isKeyboardUp)
    }

    /// As long as the sentence stands that speaks of it.
    func testABarWhoseMessageIsGoneSaysSo() async throws {
        try await begin()
        field.insertText("hello")
        try await quote(29, 28)
        let words = page.composer.value.quotes.map(\.excerpt)
        try room.publish(Records.timeline(rows(0..<29)).with(rows: rows(0..<29)))
        try await waitUntil("deleted") { self.model.view.lines.filter(\.isMessage).count == 29 }
        XCTAssertEqual(page.composer.value.quotes.map(\.excerpt), words, "said before anybody sends")
        tapSend()
        let gone = label(L10n.mobile_refusal_message_gone)
        try await waitUntil("said") { self.page.composer.value.quotes.first?.excerpt == gone }
        XCTAssertEqual(page.composer.value.quotes.last?.excerpt, words.last)
        XCTAssertEqual(page.composer.value.line?.text, label(L10n.mobile_composer_quote_unavailable))
        pass()
        try remove(1)
        try await waitForBars()
        XCTAssertNil(page.composer.value.line)
        tapSend()
        try await waitUntil("sent") { self.room.quotes.last == ["28"] }
    }

    // While older pages load

    func testTheLineWhilePagesLoad() async throws {
        try await begin(Records.timeline(rows(1..<31), more: true, from: 1000))
        var (said, heard): ([LocalizedText], [UIView]) = ([], [])
        Say.said = { said.append($0) }
        Say.heard = { heard.append($0) }
        let gate = Gate()
        room.onOlder {
            await gate.pass()
            return false
        }
        field.insertText("hello")
        composer.restore(Written(text: "", quotes: [Quote(id: "0", atMs: 0, words: nil)]))
        try await waitForBars()
        let height = page.composer.fitted
        tapSend()
        try await waitUntil("the line") { self.part("composer.cancel") != nil }
        XCTAssertTrue(field.text == "hello")
        XCTAssertEqual(part("composer.line")?.label, label(L10n.mobile_composer_quote_loading))
        XCTAssertEqual(part("composer.cancel")?.label, label(L10n.room_composer_cancel))
        XCTAssertEqual(page.sendButton.accessibilityValue, label(L10n.mobile_composer_quote_loading))
        let frame = try XCTUnwrap(part("composer.cancel")).object.accessibilityFrame
        XCTAssertGreaterThanOrEqual(min(frame.width, frame.height), 44)
        let ids = Ear.elements(page.composer).map(\.id)
        XCTAssertEqual(
            ids,
            [
                "composer.line", "composer.cancel", "composer.quote.1", "composer.quote.1.remove", "composer.field",
                "composer.send",
            ])
        try await waitUntil("said") { !said.isEmpty }
        try await settle()
        XCTAssertEqual(said, [L10n.mobile_composer_quote_loading])
        try XCTUnwrap(part("composer.cancel")).activate()
        try await waitUntil("no line") { self.part("composer.cancel") == nil && self.part("composer.line") == nil }
        XCTAssertEqual(page.composer.fitted, height)
        XCTAssertEqual(composer.state, .ready)
        XCTAssertEqual(shown, ["0"])
        XCTAssertTrue(heard.count == 1 && heard.first === page.sendButton)
        gate.open()
        try await settle()
        XCTAssertEqual(room.quotes, [], "it went out after all")
        XCTAssertTrue(field.text == "hello")
    }

    /// "Cancel" can be reached at every size, turned too.
    func testCancelHasRoom() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await begin(Records.timeline(rows(1..<31), more: true, from: 1000), size)
            try await stage.turn(.landscapeRight)
            let gate = Gate()
            room.onOlder {
                await gate.pass()
                return false
            }
            field.insertText("hello")
            composer.restore(Written(text: "", quotes: [Quote(id: "0", atMs: 0, words: nil)]))
            try await waitForBars()
            tapSend()
            try await waitUntil("the line") { self.part("composer.cancel") != nil }
            XCTAssertEqual(area.contentOffset.y, 0)
            XCTAssertGreaterThanOrEqual(area.bounds.height, 44)
            XCTAssertTrue(page.place.lineFits)
            composer.stopLoading()
            gate.open()
            try await stage.close()
            stage = nil
        }
    }
}
