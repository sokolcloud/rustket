import XCTest

@testable import RustketKit

/// The core stays suspended while the terms are pending: the move to the front resumes nothing, the
/// acceptance resumes once if the app is in front, else the next move there does; `suspend()` at
/// every move to the background as always.
@MainActor
final class TermsLifecycleTests: XCTestCase {
    private var pending = true
    /// How often the driver asked: once for each move that asks the rule.
    private var asked = 0
    private let core = FakeLife()
    private let begun = ["beginSuspended", "start"]

    private func startedDriver() async throws -> LifecycleDriver {
        let driver = LifecycleDriver(
            calls: core, tracker: CallTracker(),
            termsPending: {
                self.asked += 1
                return self.pending
            },
            started: { _ in }, log: { _ in })
        driver.launch()
        try await calls(begun)
        return driver
    }

    /// Waits until that many calls were made, then compares them.
    private func calls(_ expected: [String], line: UInt = #line) async throws {
        try await waitUntil("\(expected.count) calls") { core.calls.count >= expected.count }
        XCTAssertEqual(core.calls, expected, line: line)
    }

    func testTheRuleOfTheHold() async {
        // Pending: the move to the front resumes nothing and is held.
        let (held, resumes) = TermsHold().foreground(pending: true)
        XCTAssertFalse(resumes)
        XCTAssertEqual(held, TermsHold(inFront: true, held: true))
        // The acceptance resumes the held move once.
        let (after, now) = held.accepted(pending: false)
        XCTAssertTrue(now)
        XCTAssertFalse(after.accepted(pending: false).resumes)
        // An acceptance that did not take (still pending) resumes nothing and keeps the hold.
        let (kept, early) = held.accepted(pending: true)
        XCTAssertFalse(early)
        XCTAssertEqual(kept, held)
        // Not in front: nothing to resume; the background forgets the hold.
        XCTAssertFalse(TermsHold().accepted(pending: false).resumes)
        XCTAssertFalse(held.background().accepted(pending: false).resumes)
        // Accepted before: the move resumes, and a stray acceptance adds nothing.
        let (open, resumed) = TermsHold().foreground(pending: false)
        XCTAssertTrue(resumed)
        XCTAssertFalse(open.accepted(pending: false).resumes)
        XCTAssertTrue(TermsRules.resumes(pending: false))
        XCTAssertFalse(TermsRules.resumes(pending: true))
        XCTAssertTrue(TermsRules.takesFromOutside(pending: false))
        XCTAssertFalse(TermsRules.takesFromOutside(pending: true))
    }

    func testPendingAndTheMoveToTheFrontNoResume() async throws {
        let driver = try await startedDriver()
        defer { driver.close() }
        driver.foreground()
        // A later move, done in order, shows that this one was handled.
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(core.calls, begun + ["suspend"])
        driver.foreground()
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(core.calls, begun + ["suspend", "suspend"])
    }

    func testTheAcceptanceInFrontResumesOnce() async throws {
        let driver = try await startedDriver()
        defer { driver.close() }
        driver.foreground()
        try await waitUntil("the move asks") { asked == 1 }
        pending = false
        driver.termsAccepted()
        try await calls(begun + ["resume"])
        // A second acceptance resumes nothing more.
        driver.termsAccepted()
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(core.calls, begun + ["resume", "suspend"])
    }

    func testTheAcceptanceInTheBackgroundResumesAtTheNextMoveToTheFront() async throws {
        let driver = try await startedDriver()
        defer { driver.close() }
        driver.foreground()
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(asked, 1)
        pending = false
        driver.termsAccepted()
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(core.calls, begun + ["suspend", "suspend"])
        driver.foreground()
        try await calls(begun + ["suspend", "suspend", "resume"])
    }

    func testAStillPendingAcceptanceResumesNothing() async throws {
        let driver = try await startedDriver()
        defer { driver.close() }
        driver.foreground()
        driver.termsAccepted()
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(asked, 2)
        XCTAssertEqual(core.calls, begun + ["suspend"])
    }

    func testAcceptedBeforeEverythingIsAsBefore() async throws {
        pending = false
        let driver = try await startedDriver()
        defer { driver.close() }
        driver.foreground()
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(core.calls, begun + ["resume", "suspend"])
    }
}
