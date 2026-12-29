import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// What of a room is read, with a list that plays the screen: ten messages fill it.
@MainActor
final class ReadingModelTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let clock = ManualClock()
    private let log = FakeLog()
    private var isInFront = true
    private var row: RoomRow?
    private var messages: [LocalizedText] = []
    private var model: RoomModel!
    private var room: FakeRoom!
    private var list: ScreenList!
    private var told = 0
    private var version: UInt64 = 1

    private var reading: ReadingModel { model.reading }

    override func tearDown() async throws {
        model?.close()
        try await waitUntil("every call back") { tracker.running == 0 }
    }

    private var around: RoomSurroundings {
        RoomSurroundings(
            clock: clock.model, isInFront: { [weak self] in self?.isInFront ?? false },
            row: { [weak self] in self?.row }, tell: { [weak self] in self?.messages.append($0) })
    }

    private func made(_ opened: OpenedRoom? = nil) -> RoomModel {
        let log = log
        let model =
            opened.map {
                RoomModel(
                    $0, account: account, tracker: tracker, around: around, onGone: {}, log: { log.write($0) })
            }
            ?? RoomModel(
                chat: Chat(rid: "general"), account: account, tracker: tracker, around: around, onGone: {},
                log: { log.write($0) })
        model.draw(in: Records.setting())
        return model
    }

    /// A timeline of messages of one author, one a second.
    private func timeline(
        _ numbers: ClosedRange<Int>, _ reading: RoomReading = .firstUnread, first: Int? = nil, epoch: UInt64 = 1,
        more: Bool = false, loading: Bool = false, loaded: Bool = true, error: ErrorInfo? = nil, divider: Int? = nil,
        saved: Bool = false
    ) -> TimelineSnapshot {
        version += 1
        return Records.timeline(
            numbers.map { Records.message("\($0)", at: Int64($0) * 1000) }, epoch: epoch, more: more, loading: loading,
            loaded: loaded, error: error, divider: divider.map(String.init), saved: saved, reading: reading,
            first: first.map(String.init), version: version)
    }

    private func publish(_ timeline: TimelineSnapshot) async throws {
        // Somebody types: so the test sees when it is drawn.
        let mark = L10n.mobile_text(text: "\(timeline.version)")
        try room.publish(Records.marked(timeline, typing: mark))
        try await waitUntil("drawn") { model.typing == mark }
    }

    /// The room is open with these messages; the list stands at their end and nothing is told yet.
    private func open(_ timeline: TimelineSnapshot) async throws {
        model = made()
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        try await publish(timeline)
        list = ScreenList(model)
    }

    /// Open, and what stands at the end is told.
    private func start(_ timeline: TimelineSnapshot) async throws {
        try await open(timeline)
        try await list.stand()
        _ = new()
    }

    private func new() -> [String] {
        defer { told = room.calls.count }
        return Array(room.calls[told...])
    }

    private func shown(_ numbers: some Sequence<Int>) -> [String] { numbers.map { "shown \($0)" } }

    private static let anew = ["renewed"]

    // On screen

    func testOnlyTheLinesOfTheNewViewingCount() async throws {
        try await open(timeline(1...50, first: 45))
        XCTAssertNil(reading.bar)
        list.lay()
        XCTAssertEqual(new(), ["visible"])
        list.lay()
        XCTAssertEqual(new(), [])
        // They look the same, and are another view all the same: the list tells of it once more.
        let (number, lines) = (model.view.number, model.view.lines)
        try await waitUntil("the next viewing") { list.isCurrent }
        XCTAssertEqual(model.view.number, number + 1)
        XCTAssertEqual(model.view.lines, lines)
        list.lay(settled: false)
        XCTAssertEqual(new(), [])
        list.lay()
        XCTAssertEqual(new(), shown(41...50))
        list.lay()
        XCTAssertEqual(new(), [])
    }

    func testNothingOffTheScreen() async throws {
        try await start(timeline(1...50, first: 5))
        let ways: [(String, @MainActor (Bool) -> Void)] = [
            (
                "another page or the scene",
                {
                    self.isInFront = $0
                    self.reading.refresh()
                }
            ),
            (
                "the list",
                {
                    self.list.place.isInTransition = !$0
                    self.reading.listChanged(self.list.place)
                }
            ),
        ]
        for (way, change) in ways {
            change(false)
            XCTAssertEqual(new(), ["hidden"], way)
            XCTAssertNil(reading.bar, way)
            try await list.stand()
            XCTAssertEqual(new(), [], way)
            // Back: what stood there before does not count.
            change(true)
            XCTAssertEqual(new(), ["visible"], way)
            list.lay()
            XCTAssertEqual(new(), [], way)
            try await list.stand()
            XCTAssertEqual(new(), shown(41...50), way)
        }
        // Nobody told of it: the layout itself finds out.
        isInFront = false
        try await list.stand()
        XCTAssertEqual(new(), ["hidden"])
    }

    func testAnOldViewIsNotTold() async throws {
        try await start(timeline(1...50))
        let old = model.view
        try await publish(timeline(1...51))
        let standing = TimelineStanding(
            lines: [.init(TimelineLine(id: "m:20", atMs: 0), top: 0, bottom: 50)], free: 0...500, isAtBottom: false)
        reading.laidOut(
            RoomLayout(
                number: old.number, viewing: old.viewing, standing: standing, isSettled: true, list: list.place))
        XCTAssertEqual(new(), [])
    }

    func testSavedRowsAreNotTold() async throws {
        try await start(timeline(1...50, .notWaiting, loaded: false, saved: true))
        XCTAssertEqual(room.calls, [])
        // The same lines, of the server now.
        try await publish(timeline(1...50, first: 45))
        try await list.stand()
        XCTAssertEqual(new(), ["visible"] + shown(41...50))
    }

    // Closed, given away, another timeline

    func testNothingAfterTheEnd() async throws {
        try await start(timeline(1...50, .olderMessages, more: true))
        reading.goToNewest()
        let number = try XCTUnwrap(reading.target?.number)
        model.close()
        XCTAssertEqual(new(), ["hidden", "detach"])
        try await list.stand()
        reading.moved(number)
        reading.refresh()
        reading.listGone()
        reading.jumpToFirstUnread()
        reading.goToNewest()
        reading.markRead()
        XCTAssertEqual(new(), [])
        XCTAssertNil(reading.bar)
        XCTAssertNil(reading.toNewest)
        XCTAssertNil(reading.target)
    }

    func testARoomThatIsGivenAwayBeginsAnew() async throws {
        try await start(timeline(1...50, first: 5))
        let old = list!
        let opened = try XCTUnwrap(model.handOver())
        XCTAssertEqual(new(), ["hidden"])
        try await old.stand()
        XCTAssertEqual(new(), [])
        model = made(opened)
        try await waitUntil("drawn") { model.view.lines.count > 50 }
        list = ScreenList(model)
        try await list.stand()
        XCTAssertEqual(new(), ["visible"] + shown(41...50))
        try await old.stand()
        XCTAssertEqual(new(), [])
    }

    func testARoomThatIsHeldForAnotherTimeline() async throws {
        try await start(timeline(1...50, first: 5))
        // It has nothing to show yet: the old lines stay.
        try room.publish(Records.timeline(epoch: 2, more: true, loading: true, loaded: false, reading: .olderMessages))
        try await waitUntil("held") { model.isHeld }
        // The old lines are not the timeline that the core would mark.
        XCTAssertEqual(new(), ["hidden"])
        try list.put("30")
        try await list.stand()
        reading.goToNewest()
        try await list.go()
        XCTAssertEqual(new(), [])
        isInFront = false
        reading.refresh()
        isInFront = true
        reading.refresh()
        try await list.stand()
        XCTAssertEqual(new(), [])
        try await publish(timeline(1...50, first: 5, epoch: 2))
        list.toEnd()
        try await list.stand()
        XCTAssertEqual(new(), ["visible"] + shown(41...50))
    }

    func testAnotherTimelineIsToldAnew() async throws {
        try await start(timeline(1...50, first: 45))
        room.beginViewing()
        try await publish(timeline(1...50, first: 45, epoch: 2))
        try await list.stand()
        XCTAssertEqual(new(), ["hidden", "visible"] + shown(41...50))
    }

    // Movements

    func testAFlingTellsNothingAndLeavesAGap() async throws {
        try await start(timeline(1...50, first: 25))
        try list.fling(to: "15")
        XCTAssertEqual(new(), [])
        try await list.stand()
        XCTAssertEqual(new(), Self.anew + shown(6...15))
    }

    /// Line by line there is none.
    func testAFingerTellsAsItGoes() async throws {
        try await start(timeline(1...50, first: 5))
        try await list.drag(to: "20")
        XCTAssertEqual(new(), shown((11...40).reversed()))
    }

    /// A finger catches the fling halfway and drags on: the gap is behind it from then on.
    func testAFlingThatIsCaught() async throws {
        try await start(timeline(1...50, first: 25))
        try list.fling(to: "18")
        try await list.drag(to: "15")
        let calls = new()
        XCTAssertEqual(calls.first, "renewed")
        XCTAssertEqual(calls.filter { $0 == "renewed" }.count, 1)
        XCTAssertFalse(calls.contains("shown 25"))
    }

    func testToTheNewest() async throws {
        try await start(timeline(1...50, .notWaiting))
        XCTAssertNil(reading.toNewest)
        try await list.drag(to: "49")
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_jump_to_latest)
        try await list.drag(to: "20")
        _ = new()
        reading.goToNewest()
        XCTAssertEqual(reading.target?.place, .newest)
        // The list has not begun yet.
        try await list.stand()
        XCTAssertEqual(new(), [])
        try await list.go()
        XCTAssertNil(reading.target)
        XCTAssertNil(reading.toNewest)
        XCTAssertEqual(new(), Self.anew + shown(41...50))
        try await publish(timeline(1...51, first: 51))
        list.toEnd()
        try await list.stand()
        XCTAssertEqual(new(), shown([51]))
        // Nothing of an older movement ends a newer one.
        reading.goToNewest()
        let old = try XCTUnwrap(reading.target?.number)
        reading.goToNewest()
        reading.moved(old)
        XCTAssertNotNil(reading.target)
        XCTAssertEqual(new(), [])
    }

    func testTheTapOnTheStatusBar() async throws {
        try await start(timeline(1...50, first: 25))
        let number = reading.moves()
        try list.fling(to: "10")
        try await list.stand()
        XCTAssertEqual(new(), [])
        reading.moved(number)
        try await list.stand()
        XCTAssertEqual(new(), Self.anew + shown(1...10))
    }

    /// Whatever the room waits for, and also where nothing waits.
    func testAMovementIsANewViewingAtOnce() async throws {
        for wait in [RoomReading.firstUnread, .olderMessages, .catchingUp, .askingServer, .notWaiting] {
            try await start(timeline(1...50, wait, first: 25))
            let number = reading.moves()
            try list.fling(to: "10")
            reading.moved(number)
            try await list.stand()
            XCTAssertEqual(new(), Self.anew + shown(1...10))
            try await publish(timeline(1...50, first: 25))
            try await list.stand()
            XCTAssertEqual(new(), [])
            model.close()
            told = 0
        }
    }

    // The divider

    func testTheDividerStaysThroughOurOwnViewings() async throws {
        func divider() -> String? {
            let lines = model.view.lines
            return lines.firstIndex { model.view.item($0.id) == .divider }.map { lines[$0 + 1].id }
        }
        try await start(timeline(1...50, first: 45, divider: 45))
        XCTAssertEqual(divider(), "m:45")
        reading.goToNewest()
        try await list.go()
        // The core moves it only for a room that was away.
        try await publish(timeline(1...51, first: 51, divider: 45))
        XCTAssertEqual(divider(), "m:45")
        try await publish(timeline(1...51, .notWaiting))
        XCTAssertEqual(divider(), "m:45")
        // The person was away and is back.
        for isBack in [false, true] {
            isInFront = isBack
            reading.refresh()
        }
        try await publish(timeline(1...52, first: 52, divider: 52))
        XCTAssertEqual(divider(), "m:52")
    }

    // The bar and the button

    func testTheBarStaysThroughAShortWait() async throws {
        try await start(timeline(1...50, first: 5))
        XCTAssertEqual(reading.bar, UnreadBar(count: nil, canJump: true))
        try await publish(timeline(1...50, .catchingUp, first: 5))
        XCTAssertNotNil(reading.bar)
        try await publish(timeline(1...50, .askingServer, first: 5))
        XCTAssertNotNil(reading.bar)
        XCTAssertEqual(clock.waits, [])
        try await publish(timeline(1...50, .notWaiting))
        XCTAssertNil(reading.bar)
    }

    func testTheBarComesWhenAShortWaitLasts() async throws {
        for (wait, seconds) in [(RoomReading.catchingUp, 1), (.askingServer, 4)] {
            try await start(timeline(1...50, wait, first: 5))
            XCTAssertNil(reading.bar)
            try await waitUntil("the wait") { clock.waits == [.seconds(seconds)] }
            clock.advance(by: .seconds(seconds))
            try await waitUntil("the bar") { reading.bar != nil }
            model.close()
            told = 0
        }
    }

    func testTheNumberInTheBar() async throws {
        let three = Indicator(count: 3, variant: nil, dot: false, highlighted: true, marked: true)
        row = Records.row("general", kind: .direct, indicator: three)
        try await start(timeline(1...50, first: 5))
        XCTAssertEqual(reading.bar?.title, L10n.room_timeline_unread_count(count: 3))
        row = Records.row("general", indicator: three)
        XCTAssertEqual(reading.bar?.title, L10n.room_timeline_unread)
    }

    /// What is newer than the screen the button counts.
    func testTheBarAndTheButtonShareTheWork() async throws {
        try await start(timeline(1...50, .notWaiting))
        try await list.drag(to: "20")
        try await publish(timeline(1...53, first: 51))
        try await list.stand()
        XCTAssertNil(reading.bar)
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_new_messages(count: "3"))
        XCTAssertFalse(new().contains("shown 51"))
    }

    func testWhatComesAtTheEndIsNotCounted() async throws {
        try await start(timeline(1...50, .notWaiting))
        try await publish(timeline(1...51, first: 51))
        // The list has not followed yet.
        XCTAssertNil(reading.toNewest)
        list.toEnd()
        try await list.stand()
        XCTAssertNil(reading.toNewest)
        XCTAssertEqual(new(), shown([51]))
        // A fling was on its way when the next one came: the list did not follow.
        try await publish(timeline(1...52, first: 52))
        list.lay(settled: false)
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_new_messages(count: "1"))
    }

    // By ear

    func testWhatComesIsSaidAsANumber() async throws {
        try await start(timeline(1...50, .notWaiting))
        try await publish(timeline(1...52, first: 51))
        XCTAssertEqual(reading.said?.text, L10n.room_timeline_new_messages(count: "2"))
        let first = reading.said?.id
        try await publish(timeline(1...53, first: 51))
        try await publish(timeline(1...55, first: 51))
        XCTAssertEqual(reading.said?.id, first)
        try await waitUntil("a pause") { clock.waits == [.seconds(5)] }
        clock.advance(by: .seconds(5))
        try await waitUntil("said") { reading.said?.id != first }
        XCTAssertEqual(reading.said?.text, L10n.room_timeline_new_messages(count: "3"))
        // Off the screen nothing is said.
        let last = reading.said?.id
        isInFront = false
        reading.refresh()
        try await publish(timeline(1...56, first: 51))
        clock.advance(by: .seconds(10))
        try await quietWindow(0.05)
        XCTAssertEqual(reading.said?.id, last)
    }

    // The mark by hand

    func testAMarkByHand() async throws {
        try await start(timeline(1...50, first: 5))
        let gate = Gate()
        room.onRead { await gate.pass() }
        reading.markRead()
        reading.markRead()
        try await waitUntil("asked") { room.count("markRead") == 1 }
        XCTAssertNil(reading.said)
        gate.open()
        try await waitUntil("said") { reading.said != nil }
        XCTAssertEqual(reading.said?.text, L10n.mobile_room_marked_read)
        XCTAssertEqual(new(), ["markRead"])
        XCTAssertEqual(messages, [])
        // The bar goes by the timeline alone.
        XCTAssertNotNil(reading.bar)
    }

    func testAMarkThatFails() async throws {
        try await start(timeline(1...50, first: 5))
        room.onRead { throw FfiError.Timeout }
        reading.markRead()
        try await waitUntil("told") { !messages.isEmpty }
        XCTAssertEqual(
            messages, [L10n.mobile_room_mark_read_failed(error: Sentences.inRoom(FfiError.Timeout))])
        XCTAssertNil(reading.said)
        XCTAssertEqual(log.lines.count, 1)
    }

    // The jump

    /// Two pages, then the row; what passes by is not told.
    func testAJumpOverPages() async throws {
        try await start(timeline(101...150, .olderMessages, more: true))
        XCTAssertEqual(reading.bar?.canJump, true)
        let pages = [timeline(51...150, .olderMessages, more: true), timeline(1...150, first: 30, more: true)]
        let gate = Gate()
        room.onOlder(pages, at: gate)
        reading.jumpToFirstUnread()
        reading.jumpToFirstUnread()
        XCTAssertTrue(reading.isJumping)
        XCTAssertEqual(model.top, .loading)
        gate.open()
        try await waitUntil("found") { reading.target != nil }
        XCTAssertFalse(reading.isJumping)
        XCTAssertEqual(model.top, .more)
        XCTAssertEqual(reading.target?.place, .line("m:30"))
        XCTAssertEqual(room.count("older"), 2)
        _ = new()
        try await list.go()
        XCTAssertEqual(new(), Self.anew + shown(list.shown.compactMap { Int($0) }))
        XCTAssertTrue(list.shown.contains("30"))
        XCTAssertEqual(messages, [])
    }

    /// The core catches up meanwhile and names no message, and the count comes or goes.
    func testTheBarStaysAsItWasDuringAJump() async throws {
        func direct(_ count: UInt64) -> RoomRow {
            Records.row(
                "general", kind: .direct,
                indicator: Indicator(count: count, variant: nil, dot: false, highlighted: true, marked: true))
        }
        for (before, after) in [(3, 0), (0, 3), (3, 4)] as [(UInt64, UInt64)] {
            row = direct(before)
            try await start(timeline(101...150, .olderMessages, more: true))
            let gate = Gate()
            room.onOlder([], at: gate)
            let bar = try XCTUnwrap(reading.bar)
            XCTAssertTrue(bar.canJump)
            reading.jumpToFirstUnread()
            row = direct(after)
            try await publish(timeline(101...150, .catchingUp, more: true))
            XCTAssertTrue(reading.isJumping)
            XCTAssertEqual(reading.bar, bar)
            reading.touched()
            XCTAssertEqual(reading.bar, UnreadBar(count: after > 0 ? Int64(after) : nil, canJump: false))
            gate.open()
            model.close()
            told = 0
        }
    }

    /// The page that the top of the list has asked for is under way when the jump begins.
    func testAJumpWaitsForThePageUnderWay() async throws {
        try await start(timeline(101...150, .olderMessages, more: true))
        let gate = Gate()
        let (room, next) = (room!, timeline(1...150, first: 30, more: true))
        room.onOlder {
            await gate.pass()
            try room.publish(next)
            return true
        }
        model.topReached(model.view.number)
        reading.jumpToFirstUnread()
        gate.open()
        try await waitUntil("found") { reading.target != nil }
        XCTAssertEqual(room.count("older"), 1)
        XCTAssertEqual(clock.waits, [])
    }

    func testATouchEndsAJump() async throws {
        try await start(timeline(101...150, .olderMessages, more: true))
        let gate = Gate()
        let (room, next) = (room!, timeline(1...150, first: 30, more: true))
        room.onOlder {
            await gate.pass()
            try room.publish(next)
            return true
        }
        for end in [reading.touched, reading.goToNewest, { _ = self.reading.moves() }, reading.listGone] {
            try await list.stand()
            reading.jumpToFirstUnread()
            XCTAssertTrue(reading.isJumping)
            end()
            XCTAssertFalse(reading.isJumping)
        }
        gate.open()
        try await waitUntil("the page") { model.view.lines.count > 150 }
        try await quietWindow(0.05)
        XCTAssertNil(reading.target)
        XCTAssertEqual(messages, [])
    }

    /// A message is sent from an older place while the list has no room, or is not looked at.
    private func sendCovered() async throws {
        try await start(timeline(1...50, .olderMessages))
        try list.put("20")
        try await list.stand()
        XCTAssertNotNil(reading.toNewest)
        list.place.hasAppeared = false
        list.lay()
        reading.sends()
        reading.sent()
        XCTAssertNil(reading.target)
    }

    func testASendWaitsForTheList() async throws {
        try await sendCovered()
        list.lay()
        // The app goes to the background.
        reading.stopSeek(isLeft: true)
        XCTAssertNil(reading.target)
        list.place.hasAppeared = true
        list.lay()
        XCTAssertEqual(reading.target?.place, .newest)
        XCTAssertEqual(reading.target?.isAsked, false)
        try await list.go()
        XCTAssertNil(reading.toNewest)
        // Once.
        try list.put("20")
        for isThere in [false, true] {
            list.place.hasAppeared = isThere
            list.lay()
        }
        XCTAssertNil(reading.target)
    }

    func testASendThatWaitsEndsWithAnotherWay() async throws {
        let ways: [(String, () -> Void)] = [
            ("a finger", { self.reading.touched() }), ("the status bar", { _ = self.reading.moves() }),
            ("a message", { self.reading.show("5") }), ("another room", { self.reading.stopSeek() }),
            ("the room is left", { self.reading.end() }),
        ]
        for (what, way) in ways {
            try await sendCovered()
            way()
            list.place.hasAppeared = true
            list.lay()
            XCTAssertNotEqual(reading.target?.place, .newest, what)
            model.close()
            told = 0
        }
    }

    func testASendAtTheListsEndGoesNowhere() async throws {
        try await start(timeline(1...50, .olderMessages))
        reading.sends()
        reading.sent()
        XCTAssertNil(reading.target)
        try list.put("20")
        try await list.stand()
        reading.sends()
        reading.sent()
        XCTAssertEqual(reading.target?.isAsked, false)
        reading.goToNewest()
        XCTAssertEqual(reading.target?.isAsked, true)
    }

    func testAJumpThatFails() async throws {
        let network = ErrorInfo(kind: .network, reason: nil)
        try await start(timeline(101...150, .olderMessages, more: true))
        room.onOlder { throw FfiError.Network(reason: "x") }
        reading.jumpToFirstUnread()
        try await waitUntil("told") { !messages.isEmpty }
        XCTAssertEqual(messages, [L10n.room_timeline_history_failed])
        XCTAssertNil(reading.target)
        // The line at the top is on screen and says it.
        try await publish(timeline(101...150, .olderMessages, more: true, error: network))
        try list.put("105")
        try await list.stand()
        reading.jumpToFirstUnread()
        try await waitUntil("tried") { room.count("older") == 2 && !reading.isJumping }
        XCTAssertEqual(messages.count, 1)
        XCTAssertEqual(model.top, .failed(Sentences.inRoom(network)))
    }

    /// The top line shows its ring, not the refusal.
    func testAJumpThatIsAskedToWait() async throws {
        try await start(timeline(101...150, .olderMessages, more: true))
        let refusal = ErrorInfo(kind: .rateLimited(retryAfterMs: 2_000), reason: nil)
        let refused = timeline(101...150, .olderMessages, more: true, error: refusal)
        let room = room!
        room.onOlder {
            try room.publish(refused)
            throw FfiError.RateLimited(retryAfterMs: 2_000)
        }
        reading.jumpToFirstUnread()
        try await waitUntil("a wait") { clock.waits == [.seconds(2)] }
        XCTAssertEqual(model.top, .loading)
        let next = timeline(51...150, first: 60, more: true)
        room.onOlder {
            try room.publish(next)
            return true
        }
        clock.advance(by: .seconds(2))
        try await waitUntil("found") { reading.target != nil }
        XCTAssertEqual(reading.target?.place, .line("m:60"))
        XCTAssertEqual(messages, [])
    }

    func testWithoutANameTheOldestMessage() async throws {
        try await start(timeline(1...50, .olderMessages))
        reading.jumpToFirstUnread()
        XCTAssertEqual(reading.target?.place, .line("m:1"))
        XCTAssertEqual(messages, [])
    }

    func testNothingIsPrinted() async throws {
        try await start(timeline(1...50, first: 45))
        reading.goToNewest()
        for value in [reading, reading.target as Any, reading.bar as Any, model!] as [Any] {
            var printed = "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
            XCTAssertFalse(printed.contains("m:") || printed.contains("45"))
        }
    }
}
