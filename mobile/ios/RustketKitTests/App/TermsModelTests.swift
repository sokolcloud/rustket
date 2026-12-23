import Foundation
import XCTest

@testable import RustketKit

@MainActor
final class TermsModelTests: XCTestCase {
    private final class FakeTerms: TermsCalls, @unchecked Sendable {
        private let lock = NSLock()
        private var pending = true
        private var saves = 0
        private var failure: (any Error)?
        private var takes = true
        private let gate: Gate?

        init(pending: Bool = true, gate: Gate? = nil) {
            self.pending = pending
            self.gate = gate
        }

        var accepts: Int { lock.withLock { saves } }

        func failNext(with error: any Error) { lock.withLock { failure = error } }

        /// Whether a save that does not throw ends the pending state.
        func take(_ takes: Bool) { lock.withLock { self.takes = takes } }

        func set(pending: Bool) { lock.withLock { self.pending = pending } }

        func termsPending() -> Bool { lock.withLock { pending } }

        func acceptTerms() async throws {
            lock.withLock { saves += 1 }
            await gate?.pass()
            try lock.withLock {
                if let error = failure {
                    failure = nil
                    throw error
                }
                if takes { pending = false }
            }
        }
    }

    private let log = FakeLog()
    private let tracker = CallTracker()
    /// The state of the model each time `accepted` ran.
    private var acceptedIn: [TermsState] = []

    private func model(
        _ calls: FakeTerms, untilStarted: @escaping @MainActor () async -> Bool = { true }
    ) -> TermsModel {
        let log = log
        weak var made: TermsModel?
        let model = TermsModel(
            calls: calls, tracker: tracker, untilStarted: untilStarted,
            accepted: { if let state = made?.state { self.acceptedIn.append(state) } }, log: { log.write($0) })
        made = model
        return model
    }

    func testTheStateIsReadAtOnceAndNothingIsSavedWhenNothingIsPending() async throws {
        let calls = FakeTerms(pending: false)
        let model = model(calls)
        XCTAssertEqual(model.state, TermsState(pending: false))
        model.accept()
        XCTAssertEqual(model.state, TermsState(pending: false))
        XCTAssertEqual(TermsState(pending: true), self.model(FakeTerms()).state)
    }

    func testReadAgainTakesOnlyTheEndOfPending() async throws {
        let calls = FakeTerms()
        let model = model(calls)
        model.readAgain()
        XCTAssertEqual(model.state, TermsState(pending: true))
        calls.set(pending: false)
        model.readAgain()
        XCTAssertEqual(model.state, TermsState(pending: false))
        // Terms once shown as accepted do not come back.
        calls.set(pending: true)
        model.readAgain()
        XCTAssertEqual(model.state, TermsState(pending: false))
        // Nobody accepted anything here.
        XCTAssertEqual(acceptedIn, [])
    }

    func testReadAgainLeavesASaveUnderWayAndAClosedModelAlone() async throws {
        let start = Gate()
        let calls = FakeTerms()
        let model = model(calls) {
            await start.pass()
            return true
        }
        model.accept()
        calls.set(pending: false)
        model.readAgain()
        XCTAssertEqual(model.state, TermsState(pending: true, saving: true))
        start.open()
        try await waitUntil("accepted") { !model.state.pending }
        XCTAssertEqual(acceptedIn, [TermsState(pending: false)])

        calls.set(pending: true)
        let closed = self.model(calls)
        calls.set(pending: false)
        closed.close()
        closed.readAgain()
        XCTAssertEqual(closed.state, TermsState(pending: true))
    }

    func testTwoTapsSaveOnce() async throws {
        let gate = Gate()
        let calls = FakeTerms(gate: gate)
        let model = model(calls)
        model.accept()
        XCTAssertEqual(model.state, TermsState(pending: true, saving: true))
        model.accept()
        try await waitUntil("saving") { calls.accepts > 0 }
        model.accept()
        gate.open()
        try await waitUntil("accepted") { !acceptedIn.isEmpty }
        try await FakeLife.returns("idle") { await self.tracker.idle() }
        XCTAssertEqual(calls.accepts, 1)
        XCTAssertEqual(model.state, TermsState(pending: false))
        // The state said so before `accepted` ran.
        XCTAssertEqual(acceptedIn, [TermsState(pending: false)])
    }

    func testTheSaveWaitsForTheStart() async throws {
        let start = Gate()
        let calls = FakeTerms()
        var asked = false
        let model = model(calls) {
            asked = true
            await start.pass()
            return true
        }
        model.accept()
        try await waitUntil("waiting for the start") { asked }
        try await quietWindow(0.2)
        XCTAssertEqual(calls.accepts, 0)
        XCTAssertEqual(model.state, TermsState(pending: true, saving: true))
        start.open()
        try await waitUntil("accepted") { !model.state.pending }
        XCTAssertEqual(calls.accepts, 1)
    }

    func testAStartThatNeverComesSavesNothing() async throws {
        let calls = FakeTerms()
        let model = model(calls) { false }
        model.accept()
        try await waitUntil("failed") { model.state == TermsState(pending: true, failed: true) }
        XCTAssertEqual(calls.accepts, 0)
    }

    func testAFailureIsToldAndTheNextTrySaves() async throws {
        let gate = Gate()
        gate.open()
        let calls = FakeTerms(gate: gate)
        calls.failNext(with: NoFfiError())
        let model = model(calls)
        model.accept()
        try await waitUntil("failed") { !model.state.saving }
        XCTAssertEqual(model.state, TermsState(pending: true, failed: true))
        XCTAssertEqual(acceptedIn, [])
        XCTAssertEqual(log.lines, ["terms not accepted: NoFfiError"])
        model.accept()
        XCTAssertEqual(model.state, TermsState(pending: true, saving: true))
        try await waitUntil("accepted") { !model.state.pending }
        XCTAssertEqual(acceptedIn.count, 1)
        XCTAssertEqual(calls.accepts, 2)
    }

    func testASaveThatLeavesTheTermsPendingFailed() async throws {
        let calls = FakeTerms()
        calls.take(false)
        let model = model(calls)
        model.accept()
        try await waitUntil("answered") { !model.state.saving }
        XCTAssertEqual(model.state, TermsState(pending: true, failed: true))
        XCTAssertEqual(acceptedIn, [])
    }

    func testCloseWhileSavingChangesNothingAndLetsTheCoreGo() async throws {
        let gate = Gate()
        var calls: FakeTerms? = FakeTerms(gate: gate)
        let core = FakeLife.Weak(object: calls)
        let model = model(calls!)
        model.accept()
        try await waitUntil("saving") { core.object?.accepts == 1 }
        calls = nil
        model.close()
        model.close()
        gate.open()
        try await FakeLife.returns("idle") { await self.tracker.idle() }
        // The save's task holds the core until it has dealt with the answer.
        try await waitUntil("the core is let go") { core.object == nil }
        XCTAssertEqual(model.state, TermsState(pending: true, saving: true))
        XCTAssertEqual(acceptedIn, [])
    }

    func testCloseBeforeTheStartSavesNothing() async throws {
        let start = Gate()
        let calls = FakeTerms()
        var returned = false
        let model = model(calls) {
            await start.pass()
            returned = true
            return true
        }
        model.accept()
        model.close()
        start.open()
        try await waitUntil("the start") { returned }
        try await quietWindow(0.2)
        XCTAssertEqual(calls.accepts, 0)
        XCTAssertEqual(model.state, TermsState(pending: true, saving: true))
    }

    func testAClosedModelHoldsNoCoreAndTakesNoTap() async throws {
        var calls: FakeTerms? = FakeTerms()
        let core = FakeLife.Weak(object: calls)
        let model = model(calls!)
        calls = nil
        XCTAssertNotNil(core.object)
        model.close()
        XCTAssertNil(core.object)
        model.accept()
        XCTAssertEqual(model.state, TermsState(pending: true))
    }
}
