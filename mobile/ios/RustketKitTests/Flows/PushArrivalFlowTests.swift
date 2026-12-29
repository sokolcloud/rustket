import RustketCore
import XCTest

@testable import RustketKit

/// Notifications that come while the app is in front, as the mock server's gateway writes them.
@MainActor
final class PushArrivalFlowTests: RoomFlowTestCase {
    private let push = FakePush(.granted, answer: .token(FakePush.bytes()))

    override func setUp() async throws {
        try await super.setUp()
        phone.push = push
        phone.passingLog.formUnion(["push token given", "push token cleared"])
    }

    func testOnlyThePushWithoutARoomIsShown() async throws {
        try await enter("reading")
        try await live()
        try await waitUntil("registered", timeout: 30) { push.registered > 0 }
        let quiet = "demo-quiet"
        let ofRooms = [
            try await mock.push(.message, in: quiet, from: "leo", "Leaves on the path"),
            try await mock.push(.thread, in: quiet, from: "leo", "Still wet"),
            try await mock.push(.encrypted, in: "demo-secret", from: "leo"),
            try await mock.push(.idOnly, in: quiet, from: "leo", "Did the kettle boil"),
            try await mock.push(.idOnly, in: quiet, from: "leo", "Too long for Apple", byGateway: true),
            try await mock.push(.call, in: "demo-dm-priya", from: "priya"),
        ]
        for (number, info) in ofRooms.enumerated() {
            let isShown = await push.arrive(info)
            XCTAssertFalse(isShown, "push \(number)")
            // It is the app that says so, not a push that nobody can read.
            XCTAssertEqual(phone.core.pushNoteApple(info)?.accountId, account.id, "push \(number)")
        }
        let test = try await mock.push(.test)
        var isShown = await push.arrive(test)
        XCTAssertTrue(isShown)
        phone.app.push.set(on: false)
        isShown = await push.arrive(test)
        XCTAssertFalse(isShown)
        for info in ["", "{}", "[]", "no JSON"] {
            isShown = await push.arrive(info)
            XCTAssertFalse(isShown)
        }
        XCTAssertEqual(phone.app.places, [])
    }
}
