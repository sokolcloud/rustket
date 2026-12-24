import XCTest

@testable import RustketKit

final class ReportGapTests: XCTestCase {
    private func lines(_ numbers: some Sequence<Int>) -> [TimelineLine] {
        numbers.map { TimelineLine(id: "\($0)", atMs: Int64($0)) }
    }

    private func starts(_ told: some Sequence<Int>, _ shown: some Sequence<Int>, in lines: [TimelineLine]) -> Bool {
        ReportGap.starts(
            reported: Dictionary(uniqueKeysWithValues: told.map { ("\($0)", Int64($0)) }),
            shown: Set(shown.map { "\($0)" }), lines: lines)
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

    /// Between two that were told a message comes late.
    func testAMessageThatComesInBetween() {
        XCTAssertTrue(starts([50, 52], [52, 53], in: lines(0..<100)))
        XCTAssertFalse(starts([50, 52], [51, 52, 53], in: lines(0..<100)))
    }
}
