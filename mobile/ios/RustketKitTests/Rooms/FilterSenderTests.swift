import Foundation
import XCTest

@testable import RustketKit

/// Which texts of the search reach the core, and when.
@MainActor
final class FilterSenderTests: XCTestCase {
    private let account = FakeAccount()
    private let clock = ManualClock()
    private let tracker = CallTracker()
    private lazy var sender = FilterSender(calls: account, tracker: tracker, clock: clock.model)

    override func tearDown() async throws {
        sender.close()
    }

    private func sent(_ filters: [String]) async throws {
        try await waitUntil("sent") { account.filters.count >= filters.count && tracker.running == 0 }
        XCTAssertEqual(account.filters, filters)
    }

    private func pauses(_ duration: Duration) async throws {
        try await waitUntil("the pause") { clock.waits == [duration] }
    }

    func testLettersWithinThePauseSendOnlyTheLast() async throws {
        for text in ["g", "ge", "gen"] {
            sender.send(text)
            try await pauses(.milliseconds(300))
            clock.advance(by: .milliseconds(200))
        }
        XCTAssertEqual(account.filters, [])
        clock.advance(by: .milliseconds(100))
        try await sent(["gen"])
        clock.advance(by: .seconds(5))
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, ["gen"])
    }

    func testNothingIsSentBeforeThePauseEnds() async throws {
        sender.send("abc")
        try await pauses(.milliseconds(300))
        clock.advance(by: .milliseconds(299))
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, [])
        clock.advance(by: .milliseconds(1))
        try await sent(["abc"])
    }

    func testTheEmptyTextIsSentAtOnceAndDropsAWaitingOne() async throws {
        sender.send("abc")
        try await pauses(.milliseconds(300))
        sender.send("")
        try await sent([""])
        clock.advance(by: .seconds(1))
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, [""])
    }

    /// The pause has ended and its task has not run yet.
    func testAPauseThatEndsAsTheSearchClosesSendsNothing() async throws {
        sender.send("abc")
        try await pauses(.milliseconds(300))
        clock.advance(by: .milliseconds(300))
        sender.send("")
        try await sent([""])
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, [""])
    }

    func testOneAtATimeInOrderAndOffTheMainThread() async throws {
        let busy = Busy()
        account.onFilter { _ in busy.enter() }
        sender.send("a")
        try await pauses(.milliseconds(300))
        clock.advance(by: .milliseconds(300))
        try await waitUntil("the first call") { busy.entered == 1 }
        sender.send("")
        sender.send("b")
        try await pauses(.milliseconds(300))
        clock.advance(by: .milliseconds(300))
        try await quietWindow(0.05)
        XCTAssertEqual(busy.entered, 1)
        busy.open()
        try await sent(["a", "", "b"])
        XCTAssertEqual(busy.most, 1)
        XCTAssertFalse(busy.wasOnMain)
    }

    func testNothingIsSentAfterClose() async throws {
        let busy = Busy()
        account.onFilter { _ in busy.enter() }
        sender.send("")
        try await waitUntil("the first call") { busy.entered == 1 }
        sender.send("")
        sender.send("abc")
        try await pauses(.milliseconds(300))
        sender.close()
        XCTAssertEqual(clock.waits, [])
        busy.open()
        sender.send("")
        sender.send("later")
        try await waitUntil("the call returned") { tracker.running == 0 }
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, [""])
        XCTAssertEqual(clock.waits, [])
    }
}

/// A call that blocks its thread, as the facade may, until it is opened.
final class Busy: @unchecked Sendable {
    private let condition = NSCondition()
    private var isOpen = false
    private var inside = 0
    private(set) var entered = 0
    private(set) var most = 0
    private(set) var wasOnMain = false

    func enter() {
        condition.lock()
        entered += 1
        inside += 1
        most = max(most, inside)
        if Thread.isMainThread { wasOnMain = true }
        // On the main thread nobody could open it.
        while !isOpen, !Thread.isMainThread { condition.wait() }
        inside -= 1
        condition.unlock()
    }

    func open() {
        condition.lock()
        isOpen = true
        condition.broadcast()
        condition.unlock()
    }
}
