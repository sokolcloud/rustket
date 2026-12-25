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

    /// Of the page: the strip, the bar over unread messages, the note, who is typing.
    func testTheLinesOfARoomGiveWayFromTheLeastImportantOn() {
        let shown = [364, 363, 344, 343, 264, 263, 164, 163, 104].map { total -> [Bool] in
            LayoutRules.roomColumn(total: total, bottom: 60, optional: [60, 100, 80, 20], row: 44).shown
        }
        XCTAssertEqual(
            shown,
            [
                [true, true, true, true], [true, true, true, false], [true, true, true, false],
                // The typing line is so low that it still has room where the note has none.
                [true, true, false, true], [true, true, false, false], [true, false, true, false],
                [true, false, false, false], [false, false, false, true], [false, false, false, false],
            ])
        // The largest text, upright and turned: the bar has three lines of buttons and words.
        XCTAssertEqual(
            column(660, 0, 0, 330, 0, 96, row: 136), RoomColumn(list: 234, shown: [true, true, true, true]))
        XCTAssertEqual(
            column(300, 0, 0, 250, 0, 48, row: 136), RoomColumn(list: 252, shown: [true, false, true, true]))
    }

    func testLessThanARowIsNoList() {
        XCTAssertEqual(column(103, 60, 0, 1), RoomColumn(list: 0, shown: [true, false]))
        XCTAssertEqual(column(0, 0, 0), RoomColumn(list: 0, shown: [true]))
    }
}
