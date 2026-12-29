import XCTest

@testable import RustketKit

/// Where a tapped notification waits for the app.
@MainActor
final class PushInboxTests: XCTestCase {
    private let inbox = PushInbox()
    private var opened: [String] = []

    private func tap(_ id: String, _ seconds: TimeInterval = 0, _ userInfo: String? = nil) {
        inbox.take(
            DeliveredPush(id: id, date: Date(timeIntervalSince1970: seconds), userInfo: userInfo ?? id))
    }

    private func connect() { inbox.connect { [unowned self] in opened.append($0.userInfo) } }

    func testATapWaitsForTheAppAndTheNewestWins() async {
        connect()
        XCTAssertEqual(opened, [])
        tap("1")
        XCTAssertEqual(opened, ["1"])
        let other = PushInbox()
        for id in ["2", "3"] { other.take(DeliveredPush(id: id, date: .now, userInfo: id)) }
        other.connect { [unowned self] in opened.append($0.userInfo) }
        XCTAssertEqual(opened, ["1", "3"])
        // Once.
        other.connect { [unowned self] in opened.append($0.userInfo) }
        XCTAssertEqual(opened, ["1", "3"])
    }

    func testTwoReportsOfOneTapAreOne() async {
        tap("1", 5, "before")
        tap("1", 5, "again")
        connect()
        tap("1", 5, "late")
        XCTAssertEqual(opened, ["before"])
        // The server has sent the same push once more.
        tap("1", 6, "repeated")
        tap("2", 6, "another")
        XCTAssertEqual(opened, ["before", "repeated", "another"])
    }

    func testANewAppTakesThePlaceOfTheOld() async {
        connect()
        var second = 0
        inbox.connect { _ in second += 1 }
        tap("1")
        XCTAssertEqual(opened, [])
        XCTAssertEqual(second, 1)
    }

    func testNothingIsPrinted() async {
        tap("id-7Hq", 0, "content-7Hq")
        var text = "\(inbox)" + String(reflecting: inbox)
        dump(inbox, to: &text)
        let push = DeliveredPush(id: "id-7Hq", date: .now, userInfo: "content-7Hq")
        text += "\(push)" + String(reflecting: push)
        dump([push], to: &text)
        XCTAssertFalse(text.contains("7Hq"))
    }
}
