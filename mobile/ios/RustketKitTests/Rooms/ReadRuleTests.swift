import RustketCore
import XCTest

@testable import RustketKit

/// "Mark rooms as read": how the choice comes from the core and goes back.
@MainActor
final class ReadRuleTests: XCTestCase {
    private let core = FakeCore()
    private let tracker = CallTracker()

    func testItIsReadAfterTheStartAndNotBefore() async throws {
        let gate = Gate()
        core.life.hold(.start, at: gate)
        core.setMarkReadOnOpen(true)
        let app = AppModel(core: core, log: { _ in })
        app.launch()
        app.readRule.set(marksOnOpen: false)
        try await quietWindow(0.05)
        XCTAssertNil(app.readRule.marksOnOpen)
        gate.open()
        try await waitUntil("read") { app.readRule.marksOnOpen != nil }
        XCTAssertEqual(app.readRule.marksOnOpen, true)
        XCTAssertEqual(core.savedRules, [true])
        try await closeInTime(app)
        app.readRule.set(marksOnOpen: false)
        try await quietWindow(0.05)
        XCTAssertEqual(core.savedRules, [true])
    }

    func testOfABurstTheLastIsWritten() async throws {
        let model = ReadRuleModel(calls: core, tracker: tracker)
        model.read()
        try await waitUntil("read") { model.marksOnOpen != nil }
        XCTAssertEqual(model.marksOnOpen, false)
        let busy = Busy()
        core.onRule { busy.enter() }
        model.set(marksOnOpen: true)
        XCTAssertEqual(model.marksOnOpen, true)
        try await waitUntil("the first write") { busy.entered == 1 }
        for on in [false, true, false] { model.set(marksOnOpen: on) }
        busy.open()
        try await waitUntil("written") { core.savedRules.count == 2 && tracker.running == 0 }
        try await quietWindow(0.05)
        XCTAssertEqual(core.savedRules, [true, false])
        XCTAssertEqual(busy.most, 1)
        XCTAssertFalse(busy.wasOnMain)
        // Nothing changed.
        model.set(marksOnOpen: false)
        try await quietWindow(0.05)
        XCTAssertEqual(core.savedRules.count, 2)
        model.close()
    }
}
