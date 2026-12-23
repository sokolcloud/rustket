import XCTest

@testable import RustketKit

final class SceneTrackerTests: XCTestCase {
    func testTheMovesOfEveryTrip() {
        let table: [(String, [SceneTracker.Phase], [SceneTracker.Move?])] = [
            ("the first active", [.active], [.foreground]),
            ("inactive, then active", [.active, .inactive, .active], [.foreground, nil, nil]),
            ("inactive at the start", [.inactive, .active], [nil, .foreground]),
            ("background, then active", [.active, .background, .active], [.foreground, .background, .foreground]),
            ("two backgrounds in a row", [.active, .background, .background], [.foreground, .background, nil]),
            ("background before the first active", [.background, .active], [nil, .foreground]),
            (
                "a sheet, then a trip",
                [.active, .inactive, .active, .background, .inactive, .active],
                [.foreground, nil, nil, .background, nil, .foreground]
            ),
        ]
        for (name, phases, moves) in table {
            var tracker = SceneTracker()
            XCTAssertEqual(phases.map { tracker.take($0) }, moves, name)
        }
    }
}
