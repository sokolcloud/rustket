import XCTest

@testable import RustketApp

@MainActor
final class QuestionGateTests: XCTestCase {
    private var now = ContinuousClock.now
    private var isInSight = true
    private var seen = 0

    private func gate() -> QuestionGate {
        let gate = QuestionGate(now: { self.now }, isInSight: { self.isInSight })
        gate.seen = { self.seen += 1 }
        return gate
    }

    private func pass(_ milliseconds: Int) { now += .milliseconds(milliseconds) }

    func testItOpensAfterItsTimeInSight() {
        let gate = gate()
        XCTAssertFalse(gate.accepts(), "without a question")
        gate.asks(true)
        gate.look()
        pass(799)
        XCTAssertFalse(gate.accepts())
        pass(1)
        XCTAssertTrue(gate.accepts())
        gate.asks(false)
        XCTAssertFalse(gate.accepts())
        // Another question, right after this one.
        gate.asks(true)
        gate.look()
        XCTAssertFalse(gate.accepts())
        XCTAssertEqual(seen, 2)
    }

    func testWhatStoodOverItBeginsTheTimeAnew() {
        let gate = gate()
        gate.asks(true)
        gate.look()
        pass(5000)
        isInSight = false
        gate.look()
        XCTAssertFalse(gate.accepts())
        isInSight = true
        XCTAssertFalse(gate.accepts(), "before anybody has looked")
        gate.look()
        pass(799)
        XCTAssertFalse(gate.accepts())
        pass(1)
        XCTAssertTrue(gate.accepts())
        XCTAssertEqual(seen, 1, "told again")
    }

    /// The finger that comes down early is not the yes when it is lifted late.
    func testAnEarlyFingerWaitsAgain() {
        let gate = gate()
        gate.asks(true)
        gate.look()
        pass(700)
        gate.touched()
        pass(200)
        XCTAssertFalse(gate.accepts())
        pass(600)
        gate.touched()
        XCTAssertTrue(gate.accepts())
    }

    func testItIsLookedAtByItself() async throws {
        var gate: QuestionGate? = gate()
        isInSight = false
        gate?.asks(true)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(seen, 0)
        isInSight = true
        try await waitUntil("it is seen") { self.seen == 1 }
        weak let left = gate
        gate = nil
        XCTAssertNil(left, "the page keeps its gate, and nothing else does")
    }
}
