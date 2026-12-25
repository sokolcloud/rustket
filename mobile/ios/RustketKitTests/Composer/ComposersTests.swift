import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ComposersTests: XCTestCase {
    /// Android's `theTextTypedIsKeptPerRoomAndDroppedAtSignOut`.
    func testTheTextTypedIsKeptPerRoomAndDroppedAtSignOut() async throws {
        let composers = Composers(log: { _ in })
        let (one, other) = (composers.of("r1"), composers.of("r2"))
        let out = FakeOut()
        one.open(out)
        one.typed("draft one", base: 0)
        XCTAssertTrue(other.text == "")
        // The room is left and opened again, with another field.
        one.leave(out)
        XCTAssertTrue(composers.of("r1") === one)
        XCTAssertTrue(FakeField(composers.of("r1")).shown == "draft one")
        composers.drop()
        XCTAssertTrue(one.text == "")
        XCTAssertFalse(composers.of("r1") === one)
        XCTAssertTrue(composers.of("r1").text == "")
    }
}
