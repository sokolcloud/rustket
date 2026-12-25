import UIKit
import XCTest

@testable import RustketApp

@MainActor
final class SystemTimeTests: XCTestCase {
    /// The system, counted.
    private final class Phone {
        var ended: [Int] = []
        var over: [@MainActor @Sendable () -> Void] = []
        var isOut = false

        @MainActor
        var calls: SystemTime.Calls {
            SystemTime.Calls(
                start: {
                    guard !self.isOut else { return .invalid }
                    self.over.append($0)
                    return UIBackgroundTaskIdentifier(rawValue: self.over.count)
                }, end: { self.ended.append($0.rawValue) })
        }
    }

    func testEachStartHasATaskOfItsOwnThatEndsOnce() {
        let phone = Phone()
        let time = SystemTime(phone.calls)
        let (one, two) = (time.start {}, time.start {})
        XCTAssertNotEqual(one, two)
        time.end(one)
        time.end(one)
        XCTAssertEqual(phone.ended, [1])
        time.end(two)
        XCTAssertEqual(phone.ended, [1, 2])
    }

    func testTheSystemTakesTheTimeBack() {
        let phone = Phone()
        let time = SystemTime(phone.calls)
        var number = 0
        var told = 0
        number = time.start {
            told += 1
            time.end(number)
        }
        phone.over[0]()
        XCTAssertEqual(told, 1)
        XCTAssertEqual(phone.ended, [1], "ended twice")
        // Nobody ends this one: iOS would end the app.
        _ = time.start {}
        phone.over[1]()
        XCTAssertEqual(phone.ended, [1, 2])
    }

    func testAPhoneWithoutTimeToGive() {
        let phone = Phone()
        phone.isOut = true
        let time = SystemTime(phone.calls)
        time.end(time.start {})
        XCTAssertEqual(phone.ended, [])
    }

    func testTheRealSystemTakesBothCalls() {
        let time = SystemTime()
        time.end(time.start {})
    }
}
