import RustketCore
import XCTest

@testable import RustketKit

/// When a room asks for older messages.
@MainActor
final class RoomPagingTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let log = FakeLog()
    private var model: RoomModel!
    private var room: FakeRoom!

    override func setUp() async throws {
        let log = log
        model = RoomModel(
            chat: Chat(rid: "general"), account: account, tracker: tracker, onGone: {}, log: { log.write($0) })
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open && model.view.number > 0 }
        room = try XCTUnwrap(account.opened.first)
    }

    override func tearDown() async throws {
        model.close()
        try await waitUntil("every call back") { tracker.running == 0 }
        model = nil
    }

    private func timeline(
        from first: Int, more: Bool = true, loading: Bool = false, error: ErrorInfo? = nil, epoch: UInt64 = 1
    ) -> TimelineSnapshot {
        Records.timeline(
            (first..<100).map { Records.message("\($0)", at: Int64($0) * 1000) }, epoch: epoch, more: more,
            loading: loading, error: error)
    }

    private func publish(_ timeline: TimelineSnapshot) async throws {
        try room.publish(timeline)
        try await waitUntil("drawn") {
            model.view.lines.first(where: \.isMessage)?.id == timeline.rows.first.map { "m:\($0.id)" }
                && model.view.epoch == timeline.epoch && model.top == TopState.of(timeline)
        }
    }

    private var asked: Int { room.count("older") }

    private func back() async throws {
        try await waitUntil("the answer") { tracker.running == 0 }
        await Task.yield()
    }

    func testTheTopAsksOnceForEachOldestMessage() async throws {
        let room = room!
        let next = timeline(from: 80)
        room.onOlder {
            try room.publish(next)
            return true
        }
        try await publish(timeline(from: 90))
        for _ in 0..<3 { model.topReached(model.view.number) }
        try await waitUntil("the page") { model.view.lines.contains { $0.id == "m:80" } }
        try await back()
        XCTAssertEqual(asked, 1)
        XCTAssertFalse(model.offersOlder)
        room.onOlder { true }
        model.topReached(model.view.number)
        try await waitUntil("the next") { asked == 2 }
    }

    func testTheTopDoesNotAskWhileAPageLoadsAfterAFailureOrAtTheStart() async throws {
        for other in [
            timeline(from: 90, loading: true), timeline(from: 89, error: ErrorInfo(kind: .network, reason: nil)),
            timeline(from: 88, more: false),
        ] {
            try await publish(other)
            model.topReached(model.view.number)
        }
        try await quietWindow(0.1)
        XCTAssertEqual(asked, 0)
    }

    /// The list has lines on screen that are about to go.
    func testTheTopOfOlderLinesDoesNotCount() async throws {
        try await publish(timeline(from: 90))
        let old = model.view.number
        try await publish(timeline(from: 80))
        model.topReached(old)
        try await quietWindow(0.1)
        XCTAssertEqual(asked, 0)
        model.topReached(model.view.number)
        try await waitUntil("asked") { asked == 1 }
    }

    /// The page is drawn, and its top reached, before the call that brought it returns.
    func testATopReachedUnderACallIsNotForgotten() async throws {
        let room = room!
        let gate = Gate()
        let next = timeline(from: 80)
        room.onOlder {
            guard room.count("older") == 1 else { return true }
            try room.publish(next)
            await gate.pass()
            return true
        }
        try await publish(timeline(from: 90))
        model.topReached(model.view.number)
        try await waitUntil("the page") { model.view.lines.contains { $0.id == "m:80" } }
        model.topReached(model.view.number)
        XCTAssertEqual(asked, 1)
        gate.open()
        try await waitUntil("asked again") { asked == 2 }
    }

    /// Told only of the lines before the page: nobody has scrolled to the new top.
    func testATopReachedInLinesThatAreGoneIsForgotten() async throws {
        let room = room!
        let page = Gate()
        let answer = Gate()
        let (loading, next) = (timeline(from: 90, loading: true), timeline(from: 80))
        room.onOlder {
            guard room.count("older") == 1 else { return true }
            try room.publish(loading)
            await page.pass()
            try room.publish(next)
            await answer.pass()
            return true
        }
        try await publish(timeline(from: 90))
        model.topReached(model.view.number)
        try await waitUntil("the ring") { model.top == .loading }
        model.topReached(model.view.number)
        page.open()
        try await waitUntil("the page") { model.view.lines.contains { $0.id == "m:80" } && model.top == .more }
        answer.open()
        try await back()
        try await quietWindow(0.2)
        XCTAssertEqual(asked, 1)
        model.topReached(model.view.number)
        try await waitUntil("asked again") { asked == 2 }
    }

    func testAPageThatShowedNothingOffersTheNext() async throws {
        try await publish(timeline(from: 90))
        let number = model.view.number
        model.topReached(number)
        try await waitUntil("offered") { model.offersOlder }
        XCTAssertEqual(model.view.item("top"), .top(.more, offersOlder: true))
        XCTAssertGreaterThan(model.view.number, number)
        model.topReached(model.view.number)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, 1)
        // Its tap asks, and a page that shows something ends it.
        let room = room!
        let next = timeline(from: 80)
        room.onOlder {
            try room.publish(next)
            return true
        }
        model.loadOlder()
        try await waitUntil("the page") { model.view.lines.contains { $0.id == "m:80" } }
        XCTAssertEqual(asked, 2)
        XCTAssertFalse(model.offersOlder)
        XCTAssertEqual(model.view.item("top"), .top(.more, offersOlder: false))
    }

    func testAPageThatFailsIsAskedForOnlyByHand() async throws {
        let room = room!
        let failed = timeline(from: 90, error: ErrorInfo(kind: .server, reason: "HTTP 500"))
        room.onOlder {
            try room.publish(failed)
            throw FfiError.Server(reason: "HTTP 500")
        }
        try await publish(timeline(from: 90))
        model.topReached(model.view.number)
        try await waitUntil("failed") { model.top == .failed(L10n.mobile_error_server_generic) }
        try await back()
        XCTAssertFalse(model.offersOlder)
        model.topReached(model.view.number)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, 1)
        XCTAssertEqual(model.failures, 1)
        let next = timeline(from: 80)
        room.onOlder {
            try room.publish(next)
            return true
        }
        model.loadOlder()
        XCTAssertEqual(model.top, .loading, "at once")
        model.loadOlder()
        try await waitUntil("the page") { model.view.lines.contains { $0.id == "m:80" } }
        XCTAssertEqual(asked, 2)
        XCTAssertEqual(log.lines, ["older messages not loaded: server"])
    }

    /// Only the newest timeline is drawn: the one that says "loading" may never be.
    func testARetryThatFailsIsSaidAgain() async throws {
        let room = room!
        let error = ErrorInfo(kind: .server, reason: "HTTP 500")
        let rows = timeline(from: 90).rows
        room.onOlder {
            let version = UInt64(10 * room.count("older"))
            for (step, error) in [nil, error, error].enumerated() {
                try room.publish(
                    Records.timeline(
                        rows, more: true, loading: error == nil, error: error, version: version + UInt64(step)))
            }
            throw FfiError.Server(reason: "HTTP 500")
        }
        try await publish(timeline(from: 90))
        model.topReached(model.view.number)
        for count in 1...20 {
            try await waitUntil("failed \(count) times") { model.failures == count && model.top.isFailed }
            try await back()
            XCTAssertEqual(model.failures, count)
            model.loadOlder()
        }
    }

    /// The answer to "Retry" can be ahead of the timeline that ends the wait for the first page, and that one of the
    /// timeline with the ring: once, and with its sentence.
    func testAFailedFirstPageIsSaidWithTheAnswer() async throws {
        let error = ErrorInfo(kind: .server, reason: "HTTP 500")
        let sentence = Sentences.inRoom(error)
        func timeline(_ version: UInt64, _ error: ErrorInfo?) -> TimelineSnapshot {
            Records.timeline([], more: true, loading: error == nil, loaded: false, error: error, version: version)
        }
        for isRingLate in [false, true] {
            let gate = Gate()
            let count = model.failures
            let version = UInt64(10 * (count + 1))
            room.onOlder {
                await gate.pass()
                throw FfiError.Server(reason: "HTTP 500")
            }
            try room.publish(timeline(version, error))
            try await waitUntil("failed") { model.top.isFailed && model.content == .lines }
            let first = model.failures
            XCTAssertEqual(first, 1 + count - (isRingLate ? 1 : 0))
            model.loadOlder()
            if !isRingLate {
                try room.publish(timeline(version + 1, nil))
                try await waitUntil("the ring") { model.content == .loading }
            }
            let answers = log.lines.count
            room.set(timeline(version + 2, error))
            gate.open()
            try await waitUntil("answered") { log.lines.count == answers + 1 }
            XCTAssertEqual(model.failures, first + 1)
            XCTAssertEqual(model.lastFailure, sentence)
            if isRingLate {
                try room.publish(timeline(version + 1, nil))
                try await waitUntil("the ring") { model.content == .loading }
            }
            try room.publish(timeline(version + 2, error))
            try await waitUntil("the page") { model.content == .lines }
            XCTAssertEqual(model.failures, first + 1, "counted twice")
            XCTAssertEqual(model.top, .failed(sentence))
        }
    }

    /// Refused before it was sent, the timeline does not show it: the way up must not end there.
    func testACallThatIsRefusedLeavesAWay() async throws {
        room.onOlder { throw FfiError.NotConnected }
        try await publish(timeline(from: 90))
        model.topReached(model.view.number)
        try await waitUntil("offered") { model.offersOlder }
        XCTAssertEqual(log.lines, ["older messages not loaded: notConnected"])
    }

    func testAnAnswerAfterTheEndSaysNothing() async throws {
        let gate = Gate()
        room.onOlder {
            await gate.pass()
            throw FfiError.UnknownRoom
        }
        try await publish(timeline(from: 90))
        model.loadOlder()
        try await waitUntil("asked") { asked == 1 }
        let number = model.view.number
        model.close()
        XCTAssertEqual(tracker.running, 1)
        gate.open()
        try await back()
        XCTAssertEqual(model.view.number, number)
        XCTAssertEqual(log.lines, [])
    }

    func testTheRulesOfAStalledPage() async {
        func place(_ timeline: TimelineSnapshot) -> PagePlace { PagePlace(timeline) }
        let before = place(timeline(from: 90))
        XCTAssertEqual(LoadMoreRules.stalled(before: before, after: before), before.oldest)
        XCTAssertNil(LoadMoreRules.stalled(before: before, after: place(timeline(from: 80))))
        XCTAssertNil(LoadMoreRules.stalled(before: before, after: place(timeline(from: 90, more: false))))
        XCTAssertNil(LoadMoreRules.stalled(before: before, after: place(timeline(from: 90, epoch: 2))))
        // A room whose newest messages are all hidden.
        let empty = place(timeline(from: 100))
        XCTAssertTrue(LoadMoreRules.offers(empty, stalled: LoadMoreRules.stalled(before: empty, after: empty)))
        let error = ErrorInfo(kind: .network, reason: nil)
        for other in [timeline(from: 90, loading: true), timeline(from: 90, error: error), timeline(from: 80)] {
            XCTAssertFalse(LoadMoreRules.offers(place(other), stalled: before.oldest))
        }
        XCTAssertFalse(LoadMoreRules.offers(before, stalled: nil))
    }
}
