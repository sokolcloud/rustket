import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A second tap on a button in whose place another one has come by then.
final class SecondTapTests: RoomReadingTestCase {
    private final class Hand {
        var now = ContinuousClock.now
    }

    private let hand = Hand()
    private var page: WritingController { stage.page! }
    private var field: MessageField { page.field }

    override func tearDown() async throws {
        stage?.page?.field.resignFirstResponder()
        try await super.tearDown()
    }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func tapSend() { page.sendButton.sendActions(for: .primaryActionTriggered) }

    /// Longer than anybody here waits between two looks at the clock.
    private func settle() async throws { try await Task.sleep(for: .milliseconds(300)) }

    /// A text stands there, the question came and was answered.
    private func agree() async throws {
        let timeline = Records.timeline(rows(0..<30))
        try await open(timeline)
        page.gate.now = { [hand] in hand.now }
        field.insertText("so and so")
        let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
        try room.publish(timeline.with(header: asks))
        try await waitUntil("the question") { self.part("composer.agree") != nil }
        page.gate.look()
        hand.now += QuestionGate.delay
        try XCTUnwrap(part("composer.agree")).activate()
        try await waitUntil("the field") { self.field.isEditable && !self.page.sendButton.isHidden }
        XCTAssertEqual(room.count("agree"), 1)
    }

    // "Send" after the yes

    func testASecondTapOnTheYesSendsNothing() async throws {
        try await agree()
        XCTAssertFalse(page.sendButton.isEnabled, "it takes a tap")
        XCTAssertTrue(page.sendButton.accessibilityTraits.contains(.notEnabled), "VoiceOver does not say so")
        tapSend()
        page.sendButton.accessibilityActivate()
        try await settle()
        XCTAssertEqual(room.texts.count, 0, "the second tap on the yes has sent the text")
        field.insertText(" more")
        XCTAssertTrue(field.text == "so and so more", "the field waits too")
        hand.now += QuestionGate.delay - .milliseconds(1)
        try await settle()
        XCTAssertFalse(page.sendButton.isEnabled, "too early")
        hand.now += .milliseconds(1)
        try await waitUntil("it is on by itself") { self.page.sendButton.isEnabled }
        tapSend()
        try await waitUntil("sent") { self.room.texts.count == 1 }
        XCTAssertTrue(room.texts == ["so and so more"])
    }

    /// It is no tap, and nothing else stood in its place.
    func testTheKeyOfSendWaitsForNothing() async throws {
        try await agree()
        XCTAssertFalse(page.sendButton.isEnabled)
        let key = try XCTUnwrap(field.keyCommands?.first { $0.input == "\r" && $0.modifierFlags == .command })
        _ = field.perform(try XCTUnwrap(key.action), with: key)
        try await waitUntil("sent") { self.room.texts.count == 1 }
    }

    /// The text is gone for good at the sign-out: a tap would empty the field without a word.
    func testNoSendOnceTheTextsAreDropped() async throws {
        try await open(Records.timeline(rows(0..<30)))
        field.insertText("so and so")
        XCTAssertTrue(page.sendButton.isEnabled)
        try XCTUnwrap(stage.model).writing.composer.drop()
        field.insertText("more")
        try await waitUntil("off") { !self.page.sendButton.isEnabled }
        XCTAssertTrue(stage.model?.writing.composer.text.isEmpty == true)
    }

    // "Retry" and "Discard" under a button beside the lines

    private func failed(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map { number in
            Records.message(
                "\(number)", at: Int64(number) * 1000, body: RowRecords.plain("words"), mine: true,
                delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)))
        }
    }

    /// Taps `name` of a failed message on screen.
    private func act(_ name: String) throws {
        let row = try XCTUnwrap(Ear.elements(list).last { $0.id.hasPrefix("row.") && $0.actions.count == 2 })
        try XCTUnwrap(row.actions.first { $0.name == name }).act()
    }

    func testNoButtonOfAMessageRightAfterOneThatMovesTheLines() async throws {
        let ways: [(String, @MainActor () async throws -> Void)] = [
            (
                "the keyboard's",
                {
                    try await self.waitUntilThere()
                    XCTAssertTrue(self.field.becomeFirstResponder())
                    try await waitUntil("the keyboard") { !self.page.hideButton.isHidden && !self.page.isUnderWay }
                    let button = self.page.hideButton
                    let place = button.convert(CGPoint(x: button.bounds.midX, y: button.bounds.midY), to: nil)
                    button.sendActions(for: .primaryActionTriggered)
                    try await waitUntil("no keyboard") { button.isHidden && !self.page.isUnderWay }
                    let isRow = Ear.elements(self.list).contains { row in
                        row.actions.count == 2 && row.object.accessibilityFrame.contains(place)
                    }
                    XCTAssertTrue(isRow, "no message comes there")
                }
            ),
            (
                "the newest message's",
                {
                    self.list.contentOffset.y = self.list.contentSize.height / 2
                    try await waitUntil("the button") { self.part("button.newest") != nil }
                    try XCTUnwrap(self.part("button.newest")).activate()
                    try await waitUntil("the list's end") { self.stage.model?.reading.toNewest == nil }
                }
            ),
            (
                "the bar's",
                {
                    try await waitUntil("the bar") { self.part("bar.read") != nil }
                    try XCTUnwrap(self.part("bar.read")).activate()
                    try await waitUntil("read") { self.room.count("markRead") == 1 }
                }
            ),
        ]
        for (what, tap) in ways {
            try await open(
                Records.timeline(failed(0..<40), reading: .firstUnread, first: "0"), .accessibilityMedium)
            var done: [String] = []
            let acts = controller.drawing.acts
            acts.now = { [hand] in hand.now }
            acts.retry = { _ in done.append("Retry") }
            acts.discard = { _ in done.append("Discard") }
            try await tap()
            try act("Discard")
            try act("Retry")
            XCTAssertEqual(done, [], "\(what): a message is lost or sent")
            hand.now += QuestionGate.delay
            try act("Retry")
            try act("Discard")
            XCTAssertEqual(done, ["Retry", "Discard"], what)
            field.resignFirstResponder()
            try await stage.close()
            stage = nil
        }
    }

    private func waitUntilThere() async throws {
        try await waitUntil("the page is there") {
            self.page.view.window != nil && self.page.transitionCoordinator == nil
        }
    }
}
