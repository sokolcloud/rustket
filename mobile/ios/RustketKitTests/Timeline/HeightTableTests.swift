import Foundation
import XCTest

@testable import RustketKit

#if canImport(CoreGraphics)
    import CoreGraphics
#endif

final class HeightTableTests: XCTestCase {
    private let space = HeightTable.Space(width: 1206, textSize: "large")

    private func lines(_ numbers: some Sequence<Int>, revision: UInt64 = 0) -> [TimelineLine] {
        numbers.map { TimelineLine(id: "\($0)", revision: revision, atMs: Int64($0)) }
    }

    private func table(_ numbers: Range<Int>) -> HeightTable {
        var table = HeightTable(estimate: 44)
        table.fit(space)
        table.show(lines(numbers))
        return table
    }

    func testEstimatesUntilMeasured() {
        var table = table(0..<10)
        XCTAssertEqual(table.end, 440)
        table.measured(3, 100)
        table.measured(5, 10)
        XCTAssertEqual((0...10).map { table.top($0) }, [0, 44, 88, 132, 232, 276, 286, 330, 374, 418, 462])
        XCTAssertEqual((0..<10).filter(table.isMeasured), [3, 5])
        table.measured(0, 45)
        XCTAssertEqual(table.end, 463)
    }

    func testHeightsStayWithTheirLines() {
        var table = table(10..<20)
        table.measured(0, 100)
        table.measured(9, 200)
        table.show(lines(5..<19))
        XCTAssertEqual(table.index(of: "10"), 5)
        XCTAssertNil(table.index(of: "19"))
        XCTAssertEqual(table.height(5), 100)
        XCTAssertTrue(table.isMeasured(5))
        XCTAssertEqual(table.end, 13 * 44 + 100)
        // What went is forgotten.
        table.show(lines(5..<20))
        XCTAssertEqual(table.height(14), 44)
    }

    /// The old height is the better estimate.
    func testWhatChangesAHeight() {
        let line = TimelineLine(id: "a", atMs: 1)
        let others = [
            TimelineLine(id: "a", revision: 1, atMs: 1), TimelineLine(id: "a", look: 1, atMs: 1),
            TimelineLine(id: "a", atMs: 1, startsGroup: true),
        ]
        for other in others {
            var table = HeightTable(estimate: 44)
            table.show([line])
            table.measured(0, 100)
            table.show([other])
            XCTAssertFalse(table.isMeasured(0))
            XCTAssertEqual(table.height(0), 100)
        }
        var table = table(0..<2)
        table.measured(0, 100)
        table.fit(space)
        XCTAssertTrue(table.isMeasured(0))
        table.fit(HeightTable.Space(width: 1206, textSize: "small"))
        XCTAssertFalse(table.isMeasured(0))
        XCTAssertEqual(table.height(0), 100)
    }

    func testTheLinesBetweenTwoPlaces() {
        var table = table(0..<10)
        table.measured(2, 100)
        XCTAssertEqual(table.lines(from: 0, to: 44), 0..<1)
        XCTAssertEqual(table.lines(from: 43, to: 45), 0..<2)
        XCTAssertEqual(table.lines(from: 44, to: 88), 1..<2)
        XCTAssertEqual(table.lines(from: 90, to: 100), 2..<3)
        XCTAssertEqual(table.lines(from: -500, to: 10_000), 0..<10)
        XCTAssertEqual(table.lines(from: -500, to: 0), 0..<0)
        XCTAssertEqual(table.lines(from: table.end, to: 10_000), 0..<0)
        var empty = HeightTable(estimate: 44)
        XCTAssertEqual(empty.end, 0)
        XCTAssertEqual(empty.lines(from: 0, to: 100), 0..<0)
    }
}
