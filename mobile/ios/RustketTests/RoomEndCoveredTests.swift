import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// At large text what one writes, a question or a short message can take the whole list away, and the room can get a
/// last line meanwhile that is higher than the screen. When the list is there again it stands as it stood.
final class RoomEndCoveredTests: RoomReadingTestCase {
    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge

    private var version: UInt64 = 0
    private var page: WritingController { stage.page! }

    override func tearDown() async throws {
        stage?.page?.field.resignFirstResponder()
        try await super.tearDown()
    }

    private func timeline(_ count: Int = 60, send: SendAvailability = .allowed) -> TimelineSnapshot {
        version += 1
        return Records.timeline(rows(0..<count, lines: 0), version: version, send: send)
    }

    /// The note on encryption stands below the messages, and why nothing can be written.
    private func closed(_ count: Int = 60, send: SendAvailability = .readOnly) -> TimelineSnapshot {
        version += 1
        return Records.timeline(
            rows(0..<count, lines: 0), body: .waitingKeys, version: version, send: send, encrypted: true)
    }

    private let lines = Array(repeating: "so and so", count: 6).joined(separator: "\n")

    private func open(_ language: TextLanguage = .en, isTurned: Bool) async throws {
        stage = try await RoomStage(language, size: Self.largest)
        room = try await stage.open(timeline())
        if isTurned { try await stage.turn(.landscapeRight) }
        try await rest()
        XCTAssertTrue(try seen().contains("59"))
    }

    private func close() async throws {
        page.field.resignFirstResponder()
        try await stage.close()
        (stage, room) = (nil, nil)
    }

    /// Not a point is left between what lies over the list's ends.
    private func expectNothingFree(_ what: String, line: UInt = #line) async throws {
        try await waitUntil("\(what): no list", line: line) { self.page.timeline?.isCovered == true }
        try await rest()
        let free = list.free(list.adjustedContentInset)
        XCTAssertEqual(free.upperBound - free.lowerBound, 0, "\(what): there is some room left", line: line)
    }

    private func waitForTheList(line: UInt = #line) async throws {
        try await waitUntil("the list", line: line) { self.page.timeline?.isCovered == false }
        try await rest()
    }

    /// The room is closed, and keeps a text of so many lines that a short message leaves the list nothing.
    private func openClosed() async throws {
        try await open(isTurned: true)
        page.field.insertText(lines)
        try await answerClosed()
    }

    private func underAMessage(
        _ what: String, line: UInt = #line, _ change: () throws -> Void = {}
    ) async throws {
        stage.app.messages.post(L10n.mobile_text(text: String(repeating: "so and so ", count: 20)))
        try await expectNothingFree(what, line: line)
        let count = tellings
        try change()
        try await stage.frames(20)
        try await expectNothingFree(what, line: line)
        XCTAssertEqual(tellings, count, "\(what): told, and nobody saw it", line: line)
        stage.app.messages.current.map { stage.app.messages.close($0.id) }
        try await waitForTheList(line: line)
    }

    private func goToTheEnd() async throws {
        list.contentOffset.y = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
        try await rest()
    }

    private var hasButton: Bool { Ear.element("button.newest", in: stage.window) != nil }

    /// The last line leaves the newest message no room at the list's end: it ends where the free area does.
    private func expectNewest(_ id: Int, _ what: String, line: UInt = #line) throws {
        let frame = try stage.now()
        XCTAssertTrue(seen(frame).contains("\(id)"), "\(what): the newest message is not seen", line: line)
        let end = frame.lines["m:\(id)"]?.upperBound ?? 0
        XCTAssertEqual(end, frame.free.upperBound, accuracy: 1.5, what, line: line)
        XCTAssertTrue(told.contains("\(id)"), "\(what): not told", line: line)
        XCTAssertFalse(hasButton, "\(what): a button to where the list is", line: line)
    }

    private func expectTheEnd(_ what: String, line: UInt = #line) throws {
        let frame = try stage.now()
        let end = try XCTUnwrap(frame.lines["end.note"], "\(what): the last line is not on screen", line: line)
        XCTAssertEqual(end.upperBound, frame.free.upperBound, accuracy: 1.5, what, line: line)
        XCTAssertTrue(seen(frame).isEmpty, "\(what): back at the messages", line: line)
        XCTAssertTrue(hasButton, "\(what): no button", line: line)
    }

    // The newest message was on screen

    private func ask() async throws {
        try room.publish(timeline(send: .askUnencrypted(why: .roomOff, keyLocked: false)))
        try await waitUntil("the question") { self.page.composer.value.question != nil }
    }

    private func answerClosed(_ count: Int = 60) async throws {
        try room.publish(closed(count))
        try await waitUntil("no field and no question") {
            self.page.field.accessibilityIdentifier == "composer.kept" && self.page.composer.value.question == nil
        }
        try await waitForTheList()
    }

    /// Of an upright phone only a long question takes all.
    func testTheRoomIsClosedUnderAQuestion() async throws {
        for (language, isTurned) in [(TextLanguage.ru, false), (.en, true)] {
            for count in [60, 61] {
                let what = "\(language), turned \(isTurned), \(count) messages"
                try await open(language, isTurned: isTurned)
                page.field.insertText("so and so")
                try await ask()
                try await expectNothingFree(what)
                try await answerClosed(count)
                try expectNewest(count - 1, what)
                try await close()
            }
        }
    }

    /// The turn, before which nothing was free, still goes on.
    func testTheRoomIsClosedRightAfterATurn() async throws {
        try await open(isTurned: true)
        page.field.insertText("so and so")
        try await ask()
        try await expectNothingFree("turned")
        // With it the stage would wait until the turn is long over.
        stage.stopRecording()
        try await stage.turn(.portrait)
        try await answerClosed()
        try expectNewest(59, "upright")
    }

    /// On a phone that is a little lower the keyboard and one line take all. In every frame in which the list is there
    /// the newest message ends where the composer begins.
    func testTheKeyboardOfASmallPhone() async throws {
        try await open(isTurned: true)
        // How much lower hangs on the keyboard, whose height is another one in each system.
        try await stage.openKeyboard()
        let left = page.composer.frame.minY - page.view.safeAreaInsets.top
        page.field.resignFirstResponder()
        try await waitForTheList()
        page.additionalSafeAreaInsets.top += left + 14
        try await rest()
        try await goToTheEnd()
        try expectNewest(59, "no keyboard yet")
        let recorder = WritingRecorder(page)
        recorder.start()
        defer { recorder.stop() }
        for step in 1...2 {
            try await stage.openKeyboard()
            try await expectNothingFree("keyboard \(step)")
            page.field.resignFirstResponder()
            try await waitForTheList()
            try await waitUntil("no keyboard") { !self.page.isUnderWay }
            try expectNewest(59, "no keyboard \(step)")
        }
        let frames = recorder.frames.filter { !$0.list.lines.isEmpty }
        // Few of them: the keyboard soon takes the room, and a busy machine draws less often.
        XCTAssertTrue(frames.contains(where: \.isUnderWay))
        let ways = frames.map { frame in
            frame.list.lines["m:59"].map { abs($0.upperBound - frame.composer.lowerBound) } ?? .infinity
        }
        XCTAssertLessThanOrEqual(ways.max() ?? 0, 1, "beside the composer")
        XCTAssertLessThanOrEqual(frames.map(\.hole).max() ?? 0, 1, "an empty place")
        try await stage.openKeyboard()
        page.field.insertText("so")
        try await expectNothingFree("before it is closed")
        try await answerClosed()
        try expectNewest(59, "closed")
    }

    func testAShortMessageGivesTheNewestMessageBack() async throws {
        try await openClosed()
        try expectNewest(59, "closed")
        try await underAMessage("nothing else")
        try expectNewest(59, "nothing else")
        try await underAMessage("another message") { try room.publish(closed(61)) }
        try expectNewest(60, "another message")
        try await underAMessage("another last line") { try room.publish(closed(61, send: .archived)) }
        try expectNewest(60, "another last line")
    }

    /// The message and what is typed take more than there is.
    func testTheRoomIsClosedUnderAShortMessage() async throws {
        try await open(isTurned: true)
        page.field.insertText(lines)
        try await underAMessage("closed meanwhile") { try room.publish(closed(61)) }
        XCTAssertEqual(page.field.accessibilityIdentifier, "composer.kept")
        try expectNewest(60, "closed meanwhile")
    }

    // Something else was on screen

    /// Whoever has gone to the list's end reads the last line there.
    func testWhoeverReadTheLastLineComesBackToIt() async throws {
        try await openClosed()
        try await goToTheEnd()
        try expectTheEnd("gone there")
        try await underAMessage("nothing else")
        try expectTheEnd("nothing else")
        try await underAMessage("another last line") { try room.publish(closed(61, send: .archived)) }
        try expectTheEnd("another last line")
    }

    func testWhoeverReadElsewhereFindsTheLine() async throws {
        for (what, id, hidden) in [("an old message", "m:30", CGFloat(-20)), ("the last line's middle", "end", 200)] {
            try await openClosed()
            let item = try XCTUnwrap((0..<list.numberOfItems(inSection: 0)).first { controller.line($0)?.id == id })
            for _ in 1...6 {
                let line = try XCTUnwrap(list.layoutAttributesForItem(at: IndexPath(item: item, section: 0))).frame
                list.contentOffset.y = line.minY + hidden - list.adjustedContentInset.top
                list.layoutIfNeeded()
            }
            try await rest()
            func place() throws -> CGFloat { try XCTUnwrap(stage.now().lines[id], "\(what): it is gone").lowerBound }
            let before = try place()
            try await underAMessage(what)
            XCTAssertEqual(try place(), before, accuracy: 1.5, what)
            try await underAMessage(what) { try room.publish(closed(61)) }
            XCTAssertEqual(try place(), before, accuracy: 1.5, "\(what), one more message")
            try await close()
        }
    }
}
