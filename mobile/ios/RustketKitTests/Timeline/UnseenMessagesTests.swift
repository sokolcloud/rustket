import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Ways on which a message would be marked that nobody saw, or a room would stay unread.
@MainActor
final class UnseenMessagesTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let clock = ManualClock()
    private var model: RoomModel!
    private var room: FakeRoom!
    private var list: ScreenList!
    private var version: UInt64 = 1
    private var isInFront = true
    private var told = 0

    private var reading: ReadingModel { model.reading }

    override func tearDown() async throws {
        model?.close()
        try await waitUntil("every call back") { tracker.running == 0 }
    }

    private func timeline(
        _ numbers: [Int], _ reading: RoomReading = .firstUnread, first: Int? = nil, epoch: UInt64 = 1
    ) -> TimelineSnapshot {
        version += 1
        return Records.timeline(
            numbers.map { Records.message("\($0)", at: Int64($0) * 1000) }, epoch: epoch, reading: reading,
            first: first.map(String.init), version: version)
    }

    private func publish(_ timeline: TimelineSnapshot) async throws {
        let mark = L10n.mobile_text(text: "\(timeline.version)")
        try room.publish(Records.marked(timeline, typing: mark))
        try await waitUntil("drawn") { model.typing == mark }
    }

    private func start(_ timeline: TimelineSnapshot) async throws {
        model = RoomModel(
            rid: "general", account: account, tracker: tracker,
            around: RoomSurroundings(clock: clock.model, isInFront: { [weak self] in self?.isInFront ?? false }),
            onGone: {}, log: { _ in })
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        try await publish(timeline)
        list = ScreenList(model)
        try await list.stand()
    }

    /// What the core was told since the last time.
    private func new() -> [String] {
        defer { told = room.calls.count }
        return Array(room.calls[told...])
    }

    private func shown(_ numbers: some Sequence<Int>) -> [String] { numbers.map { "shown \($0)" } }

    private func times(_ numbers: some Sequence<Int>) -> [String: Int64] {
        Dictionary(uniqueKeysWithValues: numbers.map { ("\($0)", Int64($0) * 1000) })
    }

    /// 21 to 59 were missed while the connection was cut, 60 came live before the sync was in. 5 is the first unread
    /// message all the time, and the sync ends the viewing all the same.
    func testWhatASyncFillsInIsNotRead() async throws {
        try await start(timeline(Array(1...20) + [60], .catchingUp, first: 5))
        XCTAssertEqual(new(), ["visible"] + shown(12...20) + shown([60]))
        // The old lines are still on screen, and the core has the new ones.
        let viewings = room.viewings.count
        room.beginViewing()
        let next = timeline(Array(1...60), first: 5)
        reading.take(Records.numbered(next, room.viewing))
        list.lay()
        XCTAssertEqual(new(), [])
        try await publish(next)
        try await list.stand()
        XCTAssertFalse(list.shown.contains("21"))
        XCTAssertEqual(new(), ["hidden", "visible"] + shown(51...60))
        XCTAssertFalse(
            isCovered(21_000, by: Array(room.viewings.dropFirst(viewings)), times: times(1...60)),
            "21 to 50 are marked, and nobody saw them")
    }

    /// Nothing was missed: what was told during the cut counts, and the list has nothing to do.
    func testWhatIsReadDuringACutIsToldAtOnce() async throws {
        try await start(timeline(Array(1...20), .catchingUp, first: 5))
        XCTAssertEqual(new(), ["visible"] + shown(11...20))
        try await list.drag(to: "10")
        XCTAssertEqual(new(), shown((1...10).reversed()))
        let number = model.view.number
        try await publish(timeline(Array(1...20), .notWaiting))
        XCTAssertEqual(model.view.number, number)
        list.lay()
        XCTAssertEqual(new(), [])
        XCTAssertTrue(isCovered(5_000, by: [try XCTUnwrap(room.viewings.last)], times: times(1...20)))
    }

    /// The lines that are laid out are those of an older timeline: they are told with its number.
    func testLinesOfAnOlderTimeline() async throws {
        try await start(timeline(Array(1...20), .notWaiting))
        room.beginViewing()
        let next = timeline(Array(1...15) + [20], first: 15)
        reading.take(Records.numbered(next, room.viewing))
        let before = room.calls.count
        list.lay()
        XCTAssertEqual(room.calls.count, before, "told by the lines of an older timeline")
        try await publish(next)
        list.lay()
        XCTAssertTrue(room.calls[before...].contains("shown 15"))
        XCTAssertFalse(room.calls.contains { $0.hasPrefix("late") })
    }

    /// The button to the newest was used while the server was asked: the new viewing is due, and it begins before
    /// the lines of the new timeline are made.
    func testAViewingThatBeginsBeforeTheNewLinesAreDrawn() async throws {
        try await start(timeline(Array(1...20) + [60], .askingServer))
        reading.goToNewest()
        try await list.go()
        let (before, viewings) = (room.calls.count, room.viewings.count)
        let living = LivingList(list)
        living.follows = false
        defer { living.end() }
        room.beginViewing()
        try await publish(timeline(Array(1...60), first: 21))
        try await waitUntil("told") { room.calls.count > before + 2 }
        XCTAssertFalse(living.stood.contains("21"))
        XCTAssertFalse(
            isCovered(21_000, by: Array(room.viewings.dropFirst(viewings)), times: times(1...60)),
            "21 to 50 are marked, and nobody saw them")
    }

    /// The same by the gap rule: a flick while the server was asked left a gap.
    func testAGapFromBeforeTheNewLines() async throws {
        try await start(timeline(Array(1...20) + [60], .askingServer))
        try list.fling(to: "10")
        try await list.stand()
        try list.fling(to: "60")
        // Two lines above the end: 19 was not told.
        try await list.stand()
        try list.fling(to: "9")
        try await list.stand()
        list.toEnd()
        let (before, viewings) = (room.calls.count, room.viewings.count)
        let living = LivingList(list)
        living.follows = false
        defer { living.end() }
        room.beginViewing()
        try await publish(timeline(Array(1...60), first: 21))
        try await waitUntil("told") { room.calls.count > before + 2 }
        XCTAssertFalse(living.stood.contains("21"))
        XCTAssertFalse(
            isCovered(21_000, by: Array(room.viewings.dropFirst(viewings)), times: times(1...60)),
            "21 to 50 are marked, and nobody saw them")
    }

    /// Hidden, another timeline comes with its page, and the room is in front again before it is drawn.
    func testBackBeforeTheOtherTimelineIsDrawn() async throws {
        try await start(timeline(Array(1...50), first: 5))
        isInFront = false
        reading.refresh()
        _ = new()
        let next = timeline(Array(101...150), first: 105, epoch: 2)
        reading.take(next)
        isInFront = true
        reading.refresh()
        list.lay()
        XCTAssertEqual(new(), [], "told over the lines of another timeline")
        try await publish(next)
        XCTAssertEqual(new(), ["visible"])
        list.toEnd()
        try await list.stand()
        XCTAssertEqual(new(), shown(141...150))
    }

    /// Whoever reads along: every message has a number of its own, and nothing else is told.
    func testReadingAlong() async throws {
        try await start(timeline(Array(1...50), .notWaiting))
        _ = new()
        for last in 51...53 {
            room.beginViewing()
            try await publish(timeline(Array(1...last), first: last))
            list.toEnd()
            try await list.stand()
            XCTAssertEqual(new(), shown(last - 9...last))
            XCTAssertFalse(reading.keepsDivider)
        }
    }

    /// The button to it goes on counting: what a fling passes was not seen.
    func testAFlingOverTheNewestMessage() async throws {
        try await start(timeline(Array(1...50), .notWaiting))
        try await list.drag(to: "20")
        try await publish(timeline(Array(1...52), first: 51))
        try await list.stand()
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_new_messages(count: "2"))
        try list.fling(to: "52")
        try list.fling(to: "30")
        try await list.stand()
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_new_messages(count: "2"))
    }

    /// "Mark as read" during a jump: nothing is unread any more, and the list is still sent to the oldest message.
    func testAMarkByHandDuringAJump() async throws {
        version += 1
        try await start(
            Records.timeline(
                (101...150).map { Records.message("\($0)", at: Int64($0) * 1000) }, more: true,
                reading: .olderMessages, version: version))
        let gate = Gate()
        let marked = Records.timeline(
            (51...150).map { Records.message("\($0)", at: Int64($0) * 1000) }, more: true, reading: .notWaiting,
            version: version + 1)
        room.onOlder([marked], at: gate)
        reading.jumpToFirstUnread()
        reading.markRead()
        try await waitUntil("marked") { room.count("markRead") == 1 }
        gate.open()
        try await waitUntil("the jump's end") { !reading.isJumping }
        try await waitUntil("the page") { model.view.lines.count > 100 }
        XCTAssertNil(reading.target)
    }

    func testNothingOutlivesTheRoom() async throws {
        try await start(timeline(Array(101...150), .olderMessages, first: 120))
        weak let weakReading = model.reading
        weak let weakModel = model
        reading.jumpToFirstUnread()
        reading.markRead()
        reading.goToNewest()
        try await waitUntil("marked") { room.count("markRead") == 1 && tracker.running == 0 }
        model.close()
        model = nil
        list = nil
        room = nil
        try await waitUntil("gone") { weakModel == nil && weakReading == nil }
    }
}
