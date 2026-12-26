import Foundation
import Observation
import RustketCore
import XCTest

@testable import RustketKit

/// The strip that waits for itself, with a clock moved by hand.
@MainActor
final class StripModelTests: XCTestCase {
    private let clock = ManualClock()
    private let why = ErrorInfo(kind: .network, reason: nil)

    private func model() -> StripModel {
        let model = StripModel(clock: clock.model)
        model.scene(inFront: true)
        return model
    }

    private func show(_ connection: Connection, saved: SavedData? = nil, _ model: StripModel) {
        model.show(Records.state(phase: .signedIn, connection: connection, saved: saved), at: clock.now)
    }

    private func waits(_ duration: Duration) async throws {
        try await waitUntil("a wait, there are \(clock.waits)") { clock.waits == [duration] }
    }

    private func detail(_ model: StripModel) -> LocalizedText? { model.lines(time: { _ in "" }).first?.detail }

    func testItShowsByItselfAfterTheDelay() async throws {
        let model = model()
        defer { model.close() }
        show(.connecting, model)
        try await waits(.seconds(2))
        XCTAssertFalse(model.isShown)
        // Another state of the same connection leaves the wait alone.
        clock.advance(by: .seconds(1))
        show(.connecting, model)
        try await waits(.seconds(1))
        clock.advance(by: .seconds(1))
        try await waitUntil("shown") { model.isShown }
        XCTAssertEqual(model.lines(time: { _ in "" }).map(\.text), [L10n.connection_connecting])
        try await waitUntil("no wait") { clock.waits.isEmpty }
        show(.online, model)
        XCTAssertFalse(model.isShown)
        XCTAssertEqual(model.lines(time: { _ in "" }), [])
    }

    func testItCountsDownByItselfOnlyInFront() async throws {
        let model = model()
        defer { model.close() }
        show(.reconnecting(attempt: 2, retryInMs: 3000, reason: why), model)
        for count in [3, 2, 1] {
            XCTAssertEqual(detail(model), L10n.mobile_connection_next_attempt(count: Int64(count)))
            try await waits(.seconds(1))
            let changed = expectation(description: "drawn again")
            withObservationTracking {
                _ = detail(model)
            } onChange: {
                changed.fulfill()
            }
            clock.advance(by: .seconds(1))
            await fulfillment(of: [changed], timeout: 10)
            try await waitUntil("the next second") {
                detail(model) != L10n.mobile_connection_next_attempt(count: Int64(count))
            }
        }
        XCTAssertEqual(detail(model), L10n.connection_connecting)
        XCTAssertTrue(model.isShown)
        try await waitUntil("no wait") { clock.waits.isEmpty }
        show(.reconnecting(attempt: 3, retryInMs: 8000, reason: why), model)
        try await waits(.seconds(1))
        model.scene(inFront: false)
        try await waitUntil("no wait in the background") { clock.waits.isEmpty }
        XCTAssertFalse(model.isShown)
    }

    func testTheTimeOfSavedDataIsHandedOverAsADate() async {
        let model = model()
        defer { model.close() }
        show(.offline, saved: SavedData(atMs: 1_500), model)
        var asked: [Date] = []
        let lines = model.lines { at in
            asked.append(at)
            return "11:04"
        }
        XCTAssertEqual(lines.last?.text, L10n.mobile_cache_saved_from(time: "11:04"))
        XCTAssertEqual(asked, [Date(timeIntervalSince1970: 1.5)])
    }

    /// Whoever draws the rooms reads `isShown`: a busy account must not redraw them all.
    func testAStateThatChangesNothingTellsNobody() async {
        let model = model()
        defer { model.close() }
        show(.online, model)
        nonisolated(unsafe) var told = false
        withObservationTracking {
            _ = model.isShown
            _ = model.lines(time: { _ in "" })
        } onChange: {
            told = true
        }
        show(.online, model)
        XCTAssertFalse(told)
        show(.offline, model)
        XCTAssertTrue(told)
    }

    func testCloseEndsTheWaitAndLetsTheModelGo() async throws {
        var model: StripModel? = model()
        let held = FakeLife.Weak(object: model)
        if let model { show(.connecting, model) }
        try await waits(.seconds(2))
        model?.close()
        try await waitUntil("no wait") { clock.waits.isEmpty }
        if let model { show(.offline, model) }
        model?.hold(true)
        XCTAssertEqual(model?.isShown, false)
        XCTAssertEqual(clock.waits, [])
        model = nil
        try await waitUntil("the model gone") { held.object == nil }
    }

    /// Also without `close()`, a model that waits is not held by its wait.
    func testAWaitDoesNotHoldTheModel() async throws {
        var model: StripModel? = model()
        let held = FakeLife.Weak(object: model)
        if let model { show(.connecting, model) }
        try await waits(.seconds(2))
        model = nil
        try await waitUntil("the model gone") { held.object == nil }
        clock.advance(by: .seconds(2))
    }
}
