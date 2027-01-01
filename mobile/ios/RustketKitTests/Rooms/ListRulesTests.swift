import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// What the shared table does not hold.
final class ListRulesTests: XCTestCase {
    func testTheHeadHasTheStripOnlyAtLargeText() {
        XCTAssertEqual(ListRules.head(memoryOnly: false, strip: false, encryption: false, large: true), [])
        XCTAssertEqual(ListRules.head(memoryOnly: false, strip: true, encryption: false, large: false), [])
        XCTAssertEqual(ListRules.head(memoryOnly: false, strip: true, encryption: false, large: true), [.strip])
        XCTAssertEqual(ListRules.head(memoryOnly: true, strip: true, encryption: false, large: false), [.secrets])
        XCTAssertEqual(ListRules.head(memoryOnly: true, strip: false, encryption: false, large: true), [.secrets])
        XCTAssertEqual(
            ListRules.head(memoryOnly: true, strip: true, encryption: false, large: true), [.strip, .secrets])
        XCTAssertEqual(ListRules.head(memoryOnly: false, strip: true, encryption: true, large: false), [.encryption])
        XCTAssertEqual(
            ListRules.head(memoryOnly: true, strip: true, encryption: true, large: true),
            [.strip, .encryption, .secrets])
    }

    func testSavedDataShowsItsTimeTodayAndItsDateOnAnotherDay() throws {
        let zone = try XCTUnwrap(TimeZone(identifier: "Asia/Bangkok"))
        func date(_ text: String) throws -> Date { try XCTUnwrap(ISO8601DateFormatter().date(from: text)) }
        let now = try date("2026-12-17T09:00:00+07:00")
        func label(_ at: String) throws -> String {
            SavedText.label(at: try date(at), now: now, zone: zone, time: { _ in "time" }, stamp: { _ in "stamp" })
        }
        // Both are 16 December in UTC.
        XCTAssertEqual(try label("2026-12-17T00:10:00+07:00"), "time")
        XCTAssertEqual(try label("2026-12-16T23:50:00+07:00"), "stamp")
        // A clock that was set back.
        XCTAssertEqual(try label("2026-12-18T00:10:00+07:00"), "stamp")
    }

    /// A day may begin at one o'clock: Cairo's clocks go forward at midnight.
    func testADayWithoutAMidnightIsADay() throws {
        let zone = try XCTUnwrap(TimeZone(identifier: "Africa/Cairo"))
        func date(_ text: String) throws -> Date { try XCTUnwrap(ISO8601DateFormatter().date(from: text)) }
        let days = Days(zone)
        XCTAssertEqual(days.between(try date("2026-04-24T12:00:00+03:00"), try date("2026-04-25T12:00:00+03:00")), 1)
        XCTAssertEqual(days.between(try date("2026-04-23T12:00:00+02:00"), try date("2026-04-24T01:30:00+03:00")), 1)
    }

    func testTheListHoldsStillWhileTouched() {
        var hold = ListHold("a")
        XCTAssertTrue(hold.offer("b"))
        XCTAssertEqual(hold.shown, "b")
        XCTAssertFalse(hold.hold(true))
        XCTAssertFalse(hold.offer("c"))
        XCTAssertFalse(hold.offer("d"))
        XCTAssertEqual(hold.shown, "b")
        // Let go: the newest, not every one in between.
        XCTAssertTrue(hold.hold(false))
        XCTAssertEqual(hold.shown, "d")
        XCTAssertFalse(hold.hold(false))
        // By arrival: an equal value is a newer one.
        XCTAssertTrue(hold.offer("d"))
    }
}
