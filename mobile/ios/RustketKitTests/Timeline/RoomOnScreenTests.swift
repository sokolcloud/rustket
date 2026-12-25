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

    // Settled

    private func settled(_ frames: [(offset: CGFloat, finger: CGFloat?)], app: Bool = false) -> [Bool] {
        var rule = SettledRule()
        return frames.map { rule.next(.init(offset: $0.offset, finger: $0.finger, isMovedByApp: app)) }
    }

    func testAListThatStandsStill() {
        XCTAssertEqual(settled([(0, nil), (0, nil), (0, nil), (0, nil)]), [false, false, true, true])
        XCTAssertEqual(
            settled([(0, nil), (0, nil), (0, nil), (9, nil), (9, nil)]), [false, false, true, false, false])
    }

    func testAFling() {
        XCTAssertEqual(settled([(0, nil), (90, nil), (180, nil), (260, nil)]), [false, false, false, false])
    }

    func testAListThatGoesWithTheFinger() {
        XCTAssertEqual(settled([(100, 300), (90, 310), (70, 330)]), [false, true, true])
        // Rounded to the pixels.
        XCTAssertEqual(settled([(100, 300), (90.5, 310)]), [false, true])
    }

    /// The indicator is announced as a finger, and goes down for the list to go down.
    func testTheScrollIndicatorIsNoFinger() {
        XCTAssertEqual(settled([(100, 300), (400, 310), (900, 325)]), [false, false, false])
    }

    func testTheRubberBandIsNoFinger() {
        XCTAssertEqual(settled([(0, 300), (-10, 320), (-18, 340)]), [false, false, false])
    }

    func testAFlingThatIsCaught() {
        // The finger rests on the list, which still goes on, then stands, then goes with it.
        let frames: [(CGFloat, CGFloat?)] = [(0, nil), (90, nil), (120, 300), (130, 300), (130, 300), (120, 310)]
        XCTAssertEqual(settled(frames), [false, false, false, false, false, true])
    }

    func testAMovementByTheApp() {
        XCTAssertEqual(settled([(0, nil), (0, nil), (0, nil), (0, nil)], app: true), [false, false, false, false])
        XCTAssertEqual(settled([(0, 300), (10, 290), (20, 280)], app: true), [false, false, false])
    }

    func testLinesThatComeAboveAreNoMovement() {
        var rule = SettledRule()
        for _ in 0..<3 { _ = rule.next(.init(offset: 100, finger: nil, isMovedByApp: false)) }
        rule.shifted(by: 2_000)
        XCTAssertTrue(rule.next(.init(offset: 2_100, finger: nil, isMovedByApp: false)))
    }
}
