import XCTest

@testable import RustketKit

final class RoomOnScreenTests: XCTestCase {
    private let seen = ListOnScreen(
        isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: false)

    func testEveryPartOfTheListHasToSaySo() {
        func holds(_ change: (inout ListOnScreen) -> Void) -> Bool {
            var list = seen
            change(&list)
            return RoomOnScreen.holds(isOpen: true, isInFront: true, list: list)
        }
        XCTAssertTrue(holds { _ in })
        XCTAssertFalse(holds { $0.isInKeyWindow = false })
        XCTAssertFalse(holds { $0.hasAppeared = false })
        XCTAssertFalse(holds { $0.isInTransition = true })
        XCTAssertFalse(holds { $0.isPresentedOver = true })
        XCTAssertFalse(RoomOnScreen.holds(isOpen: true, isInFront: true, list: .away))
        XCTAssertFalse(RoomOnScreen.holds(isOpen: false, isInFront: true, list: seen))
        XCTAssertFalse(RoomOnScreen.holds(isOpen: true, isInFront: false, list: seen))
    }

    func testTheRoomInFront() {
        let places: [HomePlace] = [.room(rid: "a"), .room(rid: "b")]
        XCTAssertEqual(FrontRules.room(places, isActive: true, isCovered: false), "b")
        XCTAssertNil(FrontRules.room(places, isActive: false, isCovered: false))
        XCTAssertNil(FrontRules.room(places, isActive: true, isCovered: true))
        XCTAssertNil(FrontRules.room([], isActive: true, isCovered: false))
    }
}
