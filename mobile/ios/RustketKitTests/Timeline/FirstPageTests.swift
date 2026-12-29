import RustketCore
import XCTest

@testable import RustketKit

/// The core marks a room that nobody has read yet as soon as it is told as shown: that has to wait until the first
/// page is there, however the room comes to it.
@MainActor
final class FirstPageTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private var isInFront = true
    private var model: RoomModel!
    private var room: FakeRoom!
    private var list: ScreenList!
    private var told = 0
    private var version: UInt64 = 1

    private let failure = ErrorInfo(kind: .timeout, reason: nil)

    private var reading: ReadingModel { model.reading }

    override func setUp() async throws {
        model = RoomModel(
            chat: Chat(rid: "general"), account: account, tracker: tracker,
            around: RoomSurroundings(
                clock: ManualClock().model, isInFront: { [weak self] in self?.isInFront ?? false }), onGone: {},
            log: { _ in })
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
    }

    override func tearDown() async throws {
        model.close()
        try await waitUntil("every call back") { tracker.running == 0 }
    }

    private func timeline(
        _ numbers: Range<Int>, _ reading: RoomReading = .notWaiting, epoch: UInt64 = 1, loading: Bool = false,
        loaded: Bool = true, error: ErrorInfo? = nil, saved: Bool = false
    ) -> TimelineSnapshot {
        version += 1
        return Records.timeline(
            numbers.map { Records.message("\($0)", at: Int64($0) * 1000) }, epoch: epoch, more: !loaded,
            loading: loading, loaded: loaded, error: error, saved: saved, reading: reading, version: version)
    }

    private func publish(_ timeline: TimelineSnapshot) async throws {
        let mark = L10n.mobile_text(text: "\(timeline.version)")
        try room.publish(Records.marked(timeline, typing: mark))
        try await waitUntil("drawn") { model.typing == mark }
    }

    /// The list is on the page, and stands still.
    private func stand() async throws {
        list = list ?? ScreenList(model)
        list.toEnd()
        try await list.stand()
    }

    private func new() -> [String] {
        defer { told = room.calls.count }
        return Array(room.calls[told...])
    }

    private func shown(_ numbers: Range<Int>) -> [String] { numbers.map { "shown \($0)" } }

    /// "Retry" brings the page. The list is at rest: nothing but the page tells that the room is shown.
    func testAPageThatComesAfterAnError() async throws {
        try await publish(timeline(0..<0, loaded: false, error: failure))
        XCTAssertEqual(model.content, .lines)
        try await stand()
        XCTAssertEqual(new(), [], "only an error is on screen")
        try await publish(timeline(0..<0, loading: true, loaded: false))
        try await stand()
        XCTAssertEqual(new(), [])
        try await publish(timeline(1..<4))
        XCTAssertEqual(new(), ["visible"])
        try await waitUntil("the lines of the viewing") { list.isCurrent }
        try await stand()
        XCTAssertEqual(new(), shown(1..<4))
        try await publish(timeline(1..<4))
        try await stand()
        XCTAssertEqual(new(), [])
    }

    /// What the server has sent is not yet on screen.
    func testAPageThatIsNotDrawnYet() async throws {
        try await publish(timeline(0..<0, loaded: false, error: failure))
        try await stand()
        reading.take(timeline(1..<4))
        XCTAssertEqual(new(), [])
    }

    /// A tap draws the old lines once more, as an old build does that ends late.
    func testOldLinesThatAreDrawnAfterAnotherTimelineCame() async throws {
        try await publish(timeline(1..<4))
        try await stand()
        XCTAssertEqual(new(), ["visible"] + shown(1..<4))
        reading.take(timeline(1..<4, epoch: 2))
        XCTAssertEqual(new(), ["hidden"])
        model.openSpoilers(of: "1")
        try await list.stand()
        XCTAssertEqual(new(), [])
    }

    /// Nothing says that a movement has ended whose list has gone or got other lines.
    func testAMovementThatIsBrokenOff() async throws {
        try await publish(timeline(1..<30))
        try await stand()
        reading.goToNewest()
        XCTAssertNotNil(reading.target)
        _ = new()
        try await publish(timeline(1..<30, .firstUnread, epoch: 2))
        XCTAssertNil(reading.target)
        try await stand()
        XCTAssertEqual(new(), ["hidden", "visible"] + shown(20..<30))
        reading.goToNewest()
        isInFront = false
        reading.refresh()
        XCTAssertNil(reading.target)
        isInFront = true
        reading.refresh()
        try await stand()
        XCTAssertEqual(new(), ["hidden", "visible"] + shown(20..<30))
    }

    /// The timeline that has the message is there before its lines.
    func testNobodyGoesToALineThatIsNotDrawnYet() async throws {
        try await publish(timeline(1..<30, .olderMessages))
        try await stand()
        reading.take(timeline(0..<30, .olderMessages))
        reading.jumpToFirstUnread()
        XCTAssertFalse(reading.isJumping)
        XCTAssertNil(reading.target)
        try await publish(timeline(0..<30, .olderMessages))
        XCTAssertEqual(reading.target?.place, .line("m:0"))
    }

    /// Messages that came by themselves while the page failed: they are not the room.
    func testLiveMessagesWithoutAPage() async throws {
        try await publish(timeline(1..<30, loaded: false, error: failure))
        try await stand()
        try await list.drag(to: "12")
        XCTAssertNotNil(reading.toNewest)
        // The button works all the same.
        reading.goToNewest()
        XCTAssertNotNil(reading.target)
        XCTAssertEqual(new(), [])
        // The page comes before the list is there: what stood on screen meanwhile is no part of the way.
        try await publish(timeline(1..<30, .firstUnread))
        XCTAssertEqual(new(), ["visible"])
        try await list.stand()
        XCTAssertEqual(new(), [], "told while the app moves the list")
        try await list.go()
        XCTAssertEqual(new(), ["renewed"] + shown(20..<30))
    }

    func testSavedMessagesAndThenThePage() async throws {
        try await publish(timeline(1..<4, loading: true, loaded: false, saved: true))
        try await stand()
        try await publish(timeline(1..<4, loaded: false, error: failure, saved: true))
        try await stand()
        XCTAssertEqual(new(), [])
        // Whatever else is said of them.
        try await publish(timeline(1..<4, saved: true))
        try await stand()
        XCTAssertEqual(new(), [])
        try await publish(timeline(1..<4))
        try await stand()
        XCTAssertEqual(new(), ["visible"] + shown(1..<4))
    }

    /// Another timeline begins while the room is open, and has no page yet.
    func testAnotherTimelineWithoutAPage() async throws {
        try await publish(timeline(1..<4))
        try await stand()
        XCTAssertEqual(new(), ["visible"] + shown(1..<4))
        // The old lines stay for it.
        try room.publish(timeline(0..<0, epoch: 2, loading: true, loaded: false))
        try await waitUntil("held") { model.isHeld }
        XCTAssertEqual(new(), ["hidden"])
        try await list.stand()
        XCTAssertEqual(new(), [])
        // They do not for an error.
        try await publish(timeline(0..<0, epoch: 2, loaded: false, error: failure))
        try await stand()
        XCTAssertEqual(new(), [])
        try await publish(timeline(1..<5, epoch: 2))
        try await stand()
        XCTAssertEqual(new(), ["visible"] + shown(1..<5))
        // At once an error, and on the way to somewhere: no new viewing begins with it.
        reading.goToNewest()
        try await publish(timeline(0..<0, epoch: 3, loaded: false, error: failure))
        try await stand()
        XCTAssertEqual(new(), ["hidden"])
    }

    /// Hiding waits for nothing, and is told once.
    func testLeavingWithAndWithoutAPage() async throws {
        try await publish(timeline(0..<0, loaded: false, error: failure))
        try await stand()
        func leave() {
            isInFront = false
            reading.refresh()
            isInFront = true
        }
        leave()
        XCTAssertEqual(new(), [])
        // It comes while nobody looks.
        isInFront = false
        try await publish(timeline(1..<4))
        XCTAssertEqual(new(), [])
        isInFront = true
        reading.refresh()
        XCTAssertEqual(new(), ["visible"])
        try room.publish(timeline(0..<0, epoch: 2, loading: true, loaded: false))
        try await waitUntil("held") { model.isHeld }
        leave()
        XCTAssertEqual(new(), ["hidden"])
        reading.refresh()
        XCTAssertEqual(new(), [])
        try await publish(timeline(1..<4, epoch: 2))
        XCTAssertEqual(new(), ["visible"])
        leave()
        XCTAssertEqual(new(), ["hidden"])
    }

    /// The page of a room without messages is a page too.
    func testARoomWithoutMessages() async throws {
        let place = ListOnScreen(
            isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: false)
        reading.listChanged(place)
        XCTAssertEqual(new(), [])
        try await publish(timeline(0..<0, .askingServer))
        XCTAssertEqual(model.content, .empty)
        XCTAssertEqual(new(), ["visible"])
    }

    /// The list's last line is higher than the screen: at the list's end nothing of the newest message is seen.
    func testWhatComesBelowIsCountedWhereverTheListStands() async throws {
        try await publish(timeline(1..<4))
        func lay(newest: CGFloat, isAtEnd: Bool) async throws {
            let messages = model.view.lines.filter(\.isMessage)
            let lines = messages.enumerated().map { index, line in
                let bottom = newest - CGFloat(messages.count - 1 - index) * 50
                return TimelineStanding.Line(line, top: bottom - 50, bottom: bottom)
            }
            for _ in 0..<2 {
                try await waitUntil("the lines") {
                    !reading.reporter.isVisible || reading.reporter.viewing == model.view.viewing
                }
                reading.laidOut(
                    RoomLayout(
                        number: model.view.number, viewing: model.view.viewing,
                        standing: TimelineStanding(
                            lines: lines.filter { $0.bottom > -100 }, free: 0...500, isAtBottom: isAtEnd),
                        isSettled: true,
                        list: ListOnScreen(
                            isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: false)))
            }
        }
        try await lay(newest: 500, isAtEnd: false)
        XCTAssertNil(reading.toNewest)
        XCTAssertEqual(new(), ["visible"] + shown(1..<4))
        // The next one stands below what is free.
        try await publish(timeline(1..<5))
        try await lay(newest: 550, isAtEnd: false)
        XCTAssertEqual(new(), [])
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_new_messages(count: "1"))
        // At the end nobody sees it either.
        try await lay(newest: -20, isAtEnd: true)
        XCTAssertEqual(new(), [])
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_new_messages(count: "1"))
        try await publish(timeline(1..<6))
        try await lay(newest: -20, isAtEnd: true)
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_new_messages(count: "2"))
        try await lay(newest: 500, isAtEnd: false)
        XCTAssertNil(reading.toNewest)
        // All of them have come on screen anew.
        XCTAssertEqual(new(), shown(1..<6))
    }
}
