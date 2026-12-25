import RustketCore
import XCTest

@testable import RustketKit

/// The order of the lifecycle calls, and that nobody waits for a background move that cannot come.
@MainActor
final class LifecycleDriverTests: XCTestCase {
    private typealias Outcome = FakeLife.Outcome

    private let log = FakeLog()
    private let begun = ["beginSuspended", "start"]
    private let failed = StartState.failed(
        L10n.mobile_app_start_failed(error: L10n.mobile_error_internal))
    /// What `started` was given, and the state of the driver then.
    private var startedWith: [[AccountInfo]] = []
    private var startedIn: [StartState] = []
    private var resumes = 0

    private func driver(_ core: FakeLife) -> LifecycleDriver {
        let log = log
        weak var made: LifecycleDriver?
        let driver = LifecycleDriver(
            calls: core, tracker: CallTracker(), termsPending: { false },
            started: {
                self.startedWith.append($0)
                if let state = made?.state { self.startedIn.append(state) }
            },
            resumed: {
                self.resumes += 1
                XCTAssertEqual(made?.isResumed, true)
            },
            log: { log.write($0) })
        made = driver
        return driver
    }

    /// A driver whose first start has failed.
    private func failedDriver(_ core: FakeLife) async throws -> LifecycleDriver {
        core.failNext(.start, with: FfiError.Internal(reason: "x"))
        let driver = driver(core)
        driver.launch()
        try await waitUntil("failed") { driver.state == failed }
        return driver
    }

    private func calls(_ core: FakeLife, _ expected: [String], line: UInt = #line) async throws {
        try await waitUntil("\(expected.count) calls") { core.calls.count >= expected.count }
        XCTAssertEqual(core.calls, expected, line: line)
    }

    private func returned<Value>(_ what: String, _ outcome: Outcome<Value>) async throws {
        try await waitUntil(what) { outcome.value != nil }
    }

    func testMovesWaitForStartAndRunInOrder() async throws {
        let account = AccountInfo(
            serverId: "s", url: "http://localhost", name: "n", username: nil, signedIn: false, serverVersion: nil)
        let core = FakeLife(accounts: [account])
        let gate = Gate()
        core.hold(.start, at: gate)
        let driver = driver(core)
        defer { driver.close() }
        XCTAssertEqual(driver.state, .starting)
        driver.launch()
        driver.launch()
        _ = driver.moveToBackground()
        driver.foreground()
        let last = driver.moveToBackground()
        try await calls(core, ["beginSuspended", "start"])
        XCTAssertEqual(startedWith, [])
        gate.open()
        let done = Outcome { await last.finished() }
        try await returned("the last move", done)
        XCTAssertEqual(core.calls, begun + ["suspend", "resume", "suspend"])
        XCTAssertEqual(driver.state, .started)
        // The accounts came once, before the state said so.
        XCTAssertEqual(startedWith, [[account]])
        XCTAssertEqual(startedIn, [.starting])
    }

    func testAFailedStartWaitsForRetry() async throws {
        let core = FakeLife()
        let driver = try await failedDriver(core)
        defer { driver.close() }
        XCTAssertEqual(log.lines, ["start failed: internal"])
        // It returns although nothing was suspended, and the retry suspends in its order.
        let first = Outcome { await driver.background() }
        try await returned("background after a failed start", first)
        driver.foreground()
        XCTAssertEqual(core.calls, ["beginSuspended", "start"])
        driver.retryStart()
        try await calls(core, ["beginSuspended", "start"] + begun + ["suspend", "resume"])
        XCTAssertEqual(driver.state, .started)
        XCTAssertEqual(startedWith.count, 1)
    }

    func testAPanicInStartIsAFailedStartThatCanBeRetried() async throws {
        let core = FakeLife()
        core.failNext(.start, with: NoFfiError())
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        try await waitUntil("failed") { driver.state == failed }
        XCTAssertEqual(log.lines, ["start failed: NoFfiError"])
        driver.retryStart()
        try await calls(core, ["beginSuspended", "start"] + begun)
        XCTAssertEqual(driver.state, .started)
    }

    func testAPanicInACallDoesNotEndTheLoop() async throws {
        let core = FakeLife()
        core.failNext(.secrets, with: NoFfiError())
        core.failNext(.suspend, with: NoFfiError())
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        // The move whose `suspend()` throws finishes too.
        let first = Outcome { await driver.background() }
        try await returned("a suspend that throws", first)
        driver.foreground()
        let second = Outcome { await driver.background() }
        try await returned("the next move", second)
        XCTAssertEqual(core.calls, begun + ["suspend", "resume", "suspend"])
        try await waitUntil("both lines") { log.lines.count == 2 }
        XCTAssertEqual(log.lines.sorted(), ["secretsStatus failed: NoFfiError", "suspend failed: NoFfiError"])
    }

    func testAKeychainThatHangsHoldsUpNoMove() async throws {
        let core = FakeLife()
        let gate = Gate()
        core.hold(.secrets, at: gate)
        let tracker = CallTracker()
        let driver = LifecycleDriver(
            calls: core, tracker: tracker, termsPending: { false }, started: { _ in }, log: { _ in })
        driver.launch()
        try await waitUntil("asked after the start") { core.secretsReads == 1 }
        XCTAssertEqual(core.calls, begun)
        try await FakeLife.returns("the background") { await driver.background() }
        driver.foreground()
        try await waitUntil("asked after the resume") { core.secretsReads == 2 }
        XCTAssertEqual(core.calls, begun + ["suspend", "resume"])
        try await FakeLife.returns("the next background") { await driver.background() }
        // The loop ends without them; the tracker still counts them, for the close of the app.
        driver.close()
        try await FakeLife.returns("ended") { await driver.ended() }
        let idle = Outcome { await tracker.idle() }
        try await quietWindow(0.2)
        XCTAssertNil(idle.value)
        gate.open()
        try await returned("idle", idle)
        XCTAssertEqual(core.secretsReads, 2)
    }

    func testTheLastAnswerAboutTheSecretStoreIsKept() async throws {
        let core = FakeLife()
        core.set(.platform)
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        try await waitUntil("asked") { core.secretsReads == 1 }
        try await quietWindow(0.1)
        XCTAssertFalse(driver.secretsInMemory)
        core.set(.memory)
        driver.foreground()
        try await waitUntil("memory only") { driver.secretsInMemory }
        // No answer is no news.
        core.failNext(.secrets, with: NoFfiError())
        driver.foreground()
        try await waitUntil("failed") { !log.lines.isEmpty }
        XCTAssertTrue(driver.secretsInMemory)
        core.set(.platform)
        driver.foreground()
        try await waitUntil("the platform's again") { !driver.secretsInMemory }
    }

    func testRetryTappedTwiceStartsOnce() async throws {
        let core = FakeLife()
        let driver = try await failedDriver(core)
        defer { driver.close() }
        // The second start fails too: a tap kept from before would start a third time.
        core.failNext(.start, with: NoFfiError())
        driver.retryStart()
        driver.retryStart()
        try await waitUntil("failed again") { log.lines.count == 2 }
        try await quietWindow(0.2)
        XCTAssertEqual(core.calls, ["beginSuspended", "start", "beginSuspended", "start"])
        XCTAssertEqual(driver.state, failed)
        driver.retryStart()
        try await calls(core, ["beginSuspended", "start", "beginSuspended", "start"] + begun)
        // Once started a tap does nothing.
        driver.retryStart()
        try await FakeLife.returns("background") { await driver.background() }
        XCTAssertEqual(driver.state, .started)
        XCTAssertEqual(core.calls.last, "suspend")
    }

    func testARetryDuringAStartIsNotKept() async throws {
        let core = FakeLife()
        let gate = Gate()
        core.hold(.start, at: gate)
        core.failNext(.start, with: NoFfiError())
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        try await calls(core, ["beginSuspended", "start"])
        driver.retryStart()
        gate.open()
        try await waitUntil("failed") { driver.state == failed }
        try await quietWindow(0.2)
        XCTAssertEqual(core.calls, ["beginSuspended", "start"])
    }

    func testBackgroundWaitsForAStartUnderWayAndForItsSuspend() async throws {
        let core = FakeLife()
        let start = Gate()
        let suspend = Gate()
        core.hold(.start, at: start)
        core.hold(.suspend, at: suspend)
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        try await calls(core, ["beginSuspended", "start"])
        let move = driver.moveToBackground()
        let one = Outcome { await move.finished() }
        let two = Outcome { await move.finished() }
        try await quietWindow(0.2)
        XCTAssertNil(one.value)
        start.open()
        try await calls(core, begun + ["suspend"])
        try await quietWindow(0.2)
        XCTAssertNil(one.value)
        suspend.open()
        try await returned("one", one)
        try await returned("two", two)
        // Also after it finished.
        let late = Outcome { await move.finished() }
        try await returned("late", late)
    }

    /// Not from the move to the front on, which waits for the start and for a suspension under way.
    func testItIsResumedOnceTheCoreWasTold() async throws {
        let core = FakeLife()
        let (start, suspend) = (Gate(), Gate())
        core.hold(.start, at: start)
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        driver.foreground()
        try await calls(core, begun)
        XCTAssertFalse(driver.isResumed)
        start.open()
        try await waitUntil("resumed") { driver.isResumed }
        XCTAssertEqual(core.calls, begun + ["resume"])

        core.hold(.suspend, at: suspend)
        _ = driver.moveToBackground()
        XCTAssertFalse(driver.isResumed, "at once")
        driver.foreground()
        try await calls(core, begun + ["resume", "suspend"])
        try await quietWindow(0.05)
        XCTAssertFalse(driver.isResumed)
        XCTAssertEqual(resumes, 1)
        suspend.open()
        try await waitUntil("resumed again") { driver.isResumed }
        XCTAssertEqual(resumes, 2)
    }

    /// The app was in front for a moment only: the core is told, and nobody else.
    func testItIsNotResumedWhenTheAppHasLeftAgain() async throws {
        let core = FakeLife()
        let suspend = Gate()
        core.hold(.suspend, at: suspend)
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        _ = driver.moveToBackground()
        try await calls(core, begun + ["suspend"])
        driver.foreground()
        let last = driver.moveToBackground()
        suspend.open()
        await last.finished()
        XCTAssertEqual(core.calls, begun + ["suspend", "resume", "suspend"])
        XCTAssertFalse(driver.isResumed)
        XCTAssertEqual(resumes, 0)
    }

    func testBackgroundReturnsWhenTheStartUnderWayFails() async throws {
        let core = FakeLife()
        let gate = Gate()
        core.hold(.start, at: gate)
        core.failNext(.start, with: NoFfiError())
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        try await calls(core, ["beginSuspended", "start"])
        let outcome = Outcome { await driver.background() }
        gate.open()
        try await returned("the start failed", outcome)
        XCTAssertEqual(driver.state, failed)
        XCTAssertEqual(core.calls, ["beginSuspended", "start"])
        // The move stayed in its place.
        driver.retryStart()
        try await calls(core, ["beginSuspended", "start"] + begun + ["suspend"])
    }

    func testBackgroundRightAfterATapOnRetryWaitsForItsSuspend() async throws {
        let core = FakeLife()
        let driver = try await failedDriver(core)
        defer { driver.close() }
        let gate = Gate()
        core.hold(.start, at: gate)
        driver.retryStart()
        XCTAssertEqual(driver.state, .starting)
        let outcome = Outcome { await driver.background() }
        try await calls(core, ["beginSuspended", "start", "beginSuspended", "start"])
        try await quietWindow(0.2)
        XCTAssertNil(outcome.value)
        gate.open()
        try await returned("the move", outcome)
        XCTAssertEqual(core.calls, ["beginSuspended", "start"] + begun + ["suspend"])
    }

    func testBackgroundReturnsWhenTheDriverIsClosed() async throws {
        // Closed before it was launched.
        let unused = FakeLife()
        let never = driver(unused)
        never.close()
        never.close()
        never.launch()
        never.foreground()
        never.termsAccepted()
        let before = Outcome { await never.background() }
        try await returned("closed before", before)
        let end = Outcome { await never.ended() }
        try await returned("never launched", end)
        XCTAssertEqual(unused.calls, [])

        // Closed during a suspend that hangs, with another move behind it.
        let core = FakeLife()
        let gate = Gate()
        core.hold(.suspend, at: gate)
        let driver = driver(core)
        driver.launch()
        let first = Outcome { await driver.background() }
        try await calls(core, begun + ["suspend"])
        driver.foreground()
        let second = Outcome { await driver.background() }
        try await quietWindow(0.2)
        XCTAssertNil(first.value)
        XCTAssertNil(second.value)
        driver.close()
        try await returned("the hanging suspend", first)
        try await returned("the move behind it", second)
        gate.open()
        let ended = Outcome { await driver.ended() }
        try await returned("ended", ended)
        XCTAssertEqual(core.calls, begun + ["suspend"])
        XCTAssertEqual(driver.state, .started)
    }

    func testTheMoveIsNotedWhenTheCallReturns() async throws {
        let core = FakeLife()
        let driver = driver(core)
        defer { driver.close() }
        driver.launch()
        try await calls(core, begun)
        _ = driver.moveToBackground()
        driver.foreground()
        try await calls(core, begun + ["suspend", "resume"])
    }

    func testCloseDuringAStartMakesNoFurtherCall() async throws {
        for failure in [nil, NoFfiError()] {
            let core = FakeLife()
            let gate = Gate()
            core.hold(.start, at: gate)
            if let failure { core.failNext(.start, with: failure) }
            let driver = driver(core)
            driver.launch()
            try await calls(core, ["beginSuspended", "start"])
            let move = Outcome { await driver.background() }
            let start = Outcome { await driver.untilStarted() }
            try await quietWindow(0.2)
            driver.close()
            try await returned("the move", move)
            try await returned("untilStarted", start)
            XCTAssertEqual(start.value, false)
            let ended = Outcome { await driver.ended() }
            try await quietWindow(0.2)
            XCTAssertNil(ended.value)
            gate.open()
            try await returned("ended", ended)
            XCTAssertEqual(core.calls, ["beginSuspended", "start"])
            XCTAssertEqual(startedWith, [])
            XCTAssertEqual(driver.state, .starting)
            XCTAssertEqual(log.lines, [])
        }
    }

    func testCloseInStartedMakesNoFurtherCall() async throws {
        let core = FakeLife()
        weak var made: LifecycleDriver?
        let driver = LifecycleDriver(
            calls: core, tracker: CallTracker(), termsPending: { false },
            started: { _ in made?.close() }, log: { _ in })
        made = driver
        driver.launch()
        let ended = Outcome { await driver.ended() }
        try await returned("ended", ended)
        XCTAssertEqual(core.calls, ["beginSuspended", "start"])
        XCTAssertEqual(driver.state, .starting)
    }

    func testUntilStartedThroughAFailureAndARetry() async throws {
        let core = FakeLife()
        let gate = Gate()
        core.hold(.start, at: gate)
        core.failNext(.start, with: NoFfiError())
        let driver = driver(core)
        driver.launch()
        let outcome = Outcome { await driver.untilStarted() }
        try await calls(core, ["beginSuspended", "start"])
        try await quietWindow(0.2)
        gate.open()
        try await waitUntil("failed") { driver.state == failed }
        try await quietWindow(0.2)
        XCTAssertNil(outcome.value)
        driver.retryStart()
        try await returned("started", outcome)
        XCTAssertEqual(outcome.value, true)
        let again = Outcome { await driver.untilStarted() }
        try await returned("started before", again)
        XCTAssertEqual(again.value, true)
        driver.close()
        let closed = Outcome { await driver.untilStarted() }
        try await returned("closed", closed)
        XCTAssertEqual(closed.value, false)
    }

    func testAClosedDriverLetsTheCoreGo() async throws {
        // Idle after its moves.
        var core: FakeLife? = FakeLife()
        let idle = FakeLife.Weak(object: core)
        let driver = driver(core!)
        driver.launch()
        driver.foreground()
        try await FakeLife.returns("background") { await driver.background() }
        core = nil
        XCTAssertNotNil(idle.object)
        driver.close()
        try await FakeLife.returns("ended") { await driver.ended() }
        try await waitUntil("the core gone") { idle.object == nil }

        // Waiting for a retry.
        core = FakeLife()
        let waiting = FakeLife.Weak(object: core)
        let stuck = try await failedDriver(core!)
        core = nil
        XCTAssertNotNil(waiting.object)
        stuck.close()
        try await FakeLife.returns("ended") { await stuck.ended() }
        XCTAssertNil(waiting.object)
        XCTAssertEqual(stuck.state, failed)
        withExtendedLifetime((driver, stuck)) {}
    }
}
