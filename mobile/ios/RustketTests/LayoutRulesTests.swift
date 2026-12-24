import XCTest

@testable import RustketApp

final class LayoutRulesTests: XCTestCase {
    private func column(_ total: CGFloat, _ bottom: CGFloat, _ optional: CGFloat..., row: CGFloat = 44) -> RoomColumn {
        LayoutRules.roomColumn(total: total, bottom: bottom, optional: optional, row: row)
    }

    func testAllIsShownWhereThereIsRoom() {
        XCTAssertEqual(column(700, 60, 50, 0, 20), RoomColumn(list: 570, shown: [true, true, true]))
    }

    func testALineIsShownOnlyWhileTheListKeepsARow() {
        XCTAssertEqual(column(174, 60, 50, 20), RoomColumn(list: 44, shown: [true, true]))
        XCTAssertEqual(column(173, 60, 50, 20), RoomColumn(list: 63, shown: [true, false]))
        XCTAssertEqual(column(153, 60, 50, 20), RoomColumn(list: 73, shown: [false, true]))
        XCTAssertEqual(column(104, 60, 50, 20), RoomColumn(list: 44, shown: [false, false]))
    }

    func testARowOfLargeTextNeedsMore() {
        XCTAssertEqual(column(300, 0, 150, 90, row: 136), RoomColumn(list: 150, shown: [true, false]))
        XCTAssertEqual(column(280, 0, 150, 90, row: 136), RoomColumn(list: 190, shown: [false, true]))
    }

    func testLessThanARowIsNoList() {
        XCTAssertEqual(column(103, 60, 0, 1), RoomColumn(list: 0, shown: [true, false]))
        XCTAssertEqual(column(0, 0, 0), RoomColumn(list: 0, shown: [true]))
    }
}
