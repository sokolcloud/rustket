import XCTest

@testable import RustketKit

final class ReportGapTests: XCTestCase {
    private func lines(_ numbers: some Sequence<Int>) -> [TimelineLine] {
        numbers.map { TimelineLine(id: "\($0)", atMs: Int64($0)) }
    }

    private func starts(_ told: some Sequence<Int>, _ shown: some Sequence<Int>, in lines: [TimelineLine]) -> Bool {
        starts(after: [Array(told)], shown, in: lines)
    }

    /// One turn after the other; `shown` is of the last one.
    private func starts(after turns: [[Int]], _ shown: some Sequence<Int>, in lines: [TimelineLine]) -> Bool {
        var reported: [String: ReportGap.Told] = [:]
        for (index, told) in turns.enumerated() {
            for number in told { reported["\(number)"] = ReportGap.Told(atMs: Int64(number), turn: index + 1) }
        }
        return ReportGap.starts(
            reported: reported, shown: Set(shown.map { "\($0)" }), turn: turns.count, lines: lines)
    }

    func testAMessageBetweenIsAGap() {
        let all = lines(0..<100)
        XCTAssertFalse(starts([], 5..<9, in: all))
        XCTAssertFalse(starts(50..<60, [], in: all))
        XCTAssertFalse(starts(50..<60, 55..<65, in: all))
        XCTAssertFalse(starts(50..<60, 60..<65, in: all))
        XCTAssertFalse(starts(50..<60, 45..<50, in: all))
        XCTAssertTrue(starts(50..<60, 61..<65, in: all))
        XCTAssertTrue(starts(50..<60, 45..<49, in: all))
    }

    func testADayBetweenIsNone() {
        let day = TimelineLine(id: "day", atMs: 5, isMessage: false)
        XCTAssertFalse(starts([4], [5], in: lines([4]) + [day] + lines([5])))
    }

    func testAMessageThatIsGoneCountsByItsPlace() {
        // 59 was told and is gone: 60 stands between it and 61.
        XCTAssertFalse(starts(50..<60, 60..<65, in: lines((0..<100).filter { $0 != 59 })))
        XCTAssertTrue(starts(50..<60, 61..<65, in: lines((0..<100).filter { $0 != 59 })))
        // The one that was not seen is gone.
        XCTAssertFalse(starts(50..<60, 61..<65, in: lines((0..<100).filter { $0 != 60 })))
        // 50 to 54 are gone; what lies above them was not seen.
        XCTAssertTrue(starts(50..<60, 45..<49, in: lines((0..<100).filter { !(50..<55).contains($0) })))
        // None is left.
        XCTAssertTrue(starts(50..<60, 60..<65, in: lines((0..<100).filter { !(50..<60).contains($0) })))
    }

    /// The core can count from any turn on: what was told before it is a gap between two that were told after it.
    func testWhatWasToldInAnEarlierTurn() {
        let all = lines(0..<100)
        let seen = Array(50..<100)
        XCTAssertFalse(starts(after: [seen, Array(50..<60)], 60..<70, in: all))
        XCTAssertTrue(starts(after: [seen, Array(50..<60)], 61..<71, in: all))
        XCTAssertFalse(starts(after: [seen, []], 61..<71, in: all), "nothing was told in this turn")
        XCTAssertTrue(starts(after: [seen, Array(50..<60), []], 90..<100, in: all))
        // One after the other, away from what was told first and back to it.
        let away = [Array(90..<100), Array(80..<95), Array(70..<85)]
        XCTAssertFalse(starts(after: away, 65..<75, in: all))
        XCTAssertFalse(starts(after: away, 75..<87, in: all))
        XCTAssertTrue(starts(after: away, 90..<100, in: all))
    }

    func testAGoneMessageOfALaterTurn() {
        let left = lines((0..<100).filter { $0 != 50 })
        XCTAssertTrue(starts(after: [Array(50..<100), [50]], 60..<70, in: left))
        XCTAssertFalse(starts(after: [Array(50..<100), [50]], 51..<61, in: left))
        XCTAssertTrue(starts(after: [Array(40..<90), [50]], 40..<49, in: left))
        // It was told of earlier than those around it.
        XCTAssertFalse(starts(after: [Array(50..<100), Array(51..<60)], 60..<70, in: left))
    }

    /// Between two that were told a message comes late.
    func testAMessageThatComesInBetween() {
        XCTAssertTrue(starts([50, 52], [52, 53], in: lines(0..<100)))
        XCTAssertFalse(starts([50, 52], [51, 52, 53], in: lines(0..<100)))
    }

    /// One that is gone shares its millisecond with one that nobody has seen. The core orders the two by their ids, and
    /// where the gone one stood nobody knows here.
    func testAGoneMessageOfTheSameMillisecond() {
        func told(_ times: [String: Int64]) -> [String: ReportGap.Told] {
            times.mapValues { ReportGap.Told(atMs: $0, turn: 1) }
        }
        let above = [TimelineLine(id: "unseen", atMs: 5), TimelineLine(id: "next", atMs: 6)]
        XCTAssertTrue(ReportGap.starts(reported: told(["gone": 5, "next": 6]), shown: ["next"], turn: 1, lines: above))
        let below = [TimelineLine(id: "before", atMs: 4), TimelineLine(id: "unseen", atMs: 5)]
        XCTAssertTrue(
            ReportGap.starts(reported: told(["gone": 5, "before": 4]), shown: ["before"], turn: 1, lines: below))
    }
}
