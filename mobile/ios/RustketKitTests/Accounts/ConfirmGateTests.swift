import XCTest

@testable import RustketKit

final class ConfirmGateTests: XCTestCase {
    private let start = ContinuousClock.now

    private func at(_ ms: Int) -> ContinuousClock.Instant { start + .milliseconds(ms) }

    func testItAcceptsOnlyAfterTheDelayOnScreen() {
        var gate = ConfirmGate()
        XCTAssertFalse(gate.accepts(1, at: at(5000)))
        gate.shown(1, at: at(10_000))
        XCTAssertFalse(gate.accepts(1, at: at(10_000)))
        XCTAssertFalse(gate.accepts(1, at: at(10_999)))
        XCTAssertEqual(gate.wait(1, at: at(10_999)), .milliseconds(1))
        XCTAssertTrue(gate.accepts(1, at: at(11_000)))
        XCTAssertEqual(gate.wait(1, at: at(11_500)), .zero)
        // Drawn again while it can be seen.
        gate.shown(1, at: at(11_500))
        XCTAssertTrue(gate.accepts(1, at: at(11_500)))
        // Another question is not accepted by this one's wait.
        XCTAssertFalse(gate.accepts(2, at: at(11_500)))
        XCTAssertEqual(gate.wait(2, at: at(11_500)), .seconds(1))
    }

    /// Steady taps for ten seconds: the button under them stays off.
    func testATouchDuringTheWaitStartsItAgain() {
        var gate = ConfirmGate()
        gate.shown(1, at: at(0))
        for ms in stride(from: 300, through: 9900, by: 300) {
            XCTAssertFalse(gate.accepts(1, at: at(ms)), "\(ms)")
            gate.touched(at: at(ms))
            XCTAssertEqual(gate.wait(1, at: at(ms)), .seconds(1), "\(ms)")
        }
        XCTAssertFalse(gate.accepts(1, at: at(10_899)))
        XCTAssertTrue(gate.accepts(1, at: at(10_900)))
        // The tap that answers does not put it off.
        gate.touched(at: at(10_900))
        XCTAssertTrue(gate.accepts(1, at: at(10_900)))
        // Not on screen: no wait to start.
        gate.hidden()
        gate.touched(at: at(20_000))
        XCTAssertFalse(gate.accepts(1, at: at(30_000)))
    }

    func testAnotherQuestionOrLeavingTheScreenStartsItAgain() {
        var gate = ConfirmGate()
        gate.shown(1, at: at(0))
        gate.shown(2, at: at(900))
        XCTAssertFalse(gate.accepts(2, at: at(1000)))
        XCTAssertTrue(gate.accepts(2, at: at(1900)))
        gate.hidden()
        XCTAssertFalse(gate.accepts(2, at: at(5000)))
        XCTAssertEqual(gate.wait(2, at: at(5000)), .seconds(1))
        gate.shown(2, at: at(5000))
        XCTAssertFalse(gate.accepts(2, at: at(5999)))
        XCTAssertTrue(gate.accepts(2, at: at(6000)))
    }
}
