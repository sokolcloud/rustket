import RustketCore
import XCTest

@testable import RustketKit

/// The way of the phone's address for notifications into the core.
@MainActor
final class PushTokensTests: XCTestCase {
    private let core = FakeCore()
    private let push = FakePush()
    private let tracker = CallTracker()
    private let log = FakeLog()
    private var isOn = true
    private var phases: [AccountPhase] = [.signedIn]
    private var failures: [Bool] = []
    private var tokens: PushTokens!

    override func setUp() async throws {
        let log = log
        tokens = PushTokens(
            platform: push, name: "app.sandbox", calls: core, tracker: tracker,
            isOn: { [unowned self] in isOn }, phases: { [unowned self] in phases },
            onFailed: { [unowned self] in if failures.last ?? false != $0 { failures.append($0) } },
            log: { log.write($0) })
        push.connect(
            token: { [unowned self] in tokens?.send(.token($0)) }, failed: { [unowned self] in tokens?.send(.failed) },
            arrived: { _ in false }, tapped: { _ in })
    }

    override func tearDown() async throws {
        tokens?.close()
        tokens = nil
        for number: UInt8 in 1...3 {
            XCTAssertFalse(log.lines.contains { $0.contains(FakePush.hex(number).prefix(8)) }, "a token in the log")
        }
    }

    private func registered(_ times: Int, line: UInt = #line) async throws {
        try await waitUntil("registered \(times) times, it is \(push.registered)") { push.registered >= times }
        XCTAssertEqual(push.registered, times, line: line)
    }

    /// The core has got these, and forgot one so many times.
    private func core(has given: [UInt8], cleared: Int = 0, line: UInt = #line) async throws {
        try await waitUntil("the core's calls") {
            core.pushTokens.count >= given.count && core.pushClears >= cleared && tracker.running == 0
        }
        XCTAssertTrue(core.pushTokens == given.map { FakePush.hex($0) }, "the tokens", line: line)
        XCTAssertEqual(core.pushClears, cleared, "the clears", line: line)
        XCTAssertEqual(push.unregistered, cleared, "unregistered", line: line)
    }

    private func started() async throws {
        tokens.send(.started)
        try await registered(1)
    }

    private func given() async throws {
        try await started()
        push.give()
        try await core(has: [1])
        try await waitUntil("told") { log.lines.last == "push token given" }
    }

    func testATokenIsGivenOnceEverythingHolds() async throws {
        try await given()
        XCTAssertEqual(core.pushNames, ["app.sandbox"])
        XCTAssertEqual(FakePush.hex().count, 64)
        XCTAssertEqual(PushToken(Data([0, 10, 171, 255])).hex, "000aabff")
        // Each return asks again, and the system may give another one.
        tokens.send(.check)
        try await registered(2)
        push.give(2)
        try await core(has: [1, 2])
        tokens.send(.switched)
        try await registered(3)
    }

    func testNothingIsAskedBeforeTheStart() async throws {
        for event in [PushTokens.Event.switched, .check, .accounts, .failed] { tokens.send(event) }
        push.give()
        try await quietWindow(0.05)
        try await registered(0)
        XCTAssertEqual(push.looks, 0)
        try await core(has: [])
        isOn = false
        tokens.send(.check)
        try await quietWindow(0.05)
        try await core(has: [])
    }

    func testNothingIsAskedWhileTheSwitchIsOff() async throws {
        isOn = false
        tokens.send(.started)
        // An earlier process may have registered.
        try await core(has: [], cleared: 1)
        for event in [PushTokens.Event.check, .accounts, .check] { tokens.send(event) }
        try await quietWindow(0.05)
        try await registered(0)
        try await core(has: [], cleared: 1)
    }

    func testNothingIsAskedOrClearedUntilTheAccountsAreKnown() async throws {
        phases = [.signedOut(reason: nil), .restoring]
        for event in [PushTokens.Event.started, .check, .accounts] { tokens.send(event) }
        try await waitUntil("handled") { push.looks == 3 }
        try await quietWindow(0.05)
        try await registered(0)
        try await core(has: [])
        phases = [.signedOut(reason: nil), .signedIn]
        tokens.send(.accounts)
        try await registered(1)
    }

    func testNothingIsClearedWhileTheKeychainIsLocked() async throws {
        phases = [.waitingForSecrets]
        for event in [PushTokens.Event.started, .check, .accounts] { tokens.send(event) }
        try await waitUntil("handled") { push.looks == 3 }
        try await quietWindow(0.05)
        try await registered(0)
        try await core(has: [])
    }

    func testASwitchOffClearsAlsoWhileTheAccountsAreNotKnown() async throws {
        phases = [.restoring]
        isOn = false
        tokens.send(.started)
        try await core(has: [], cleared: 1)
    }

    func testABlockClearsAlsoWhileTheAccountsAreNotKnown() async throws {
        phases = [.waitingForSecrets]
        push.permitted = .denied
        tokens.send(.started)
        try await core(has: [], cleared: 1)
    }

    func testTheLastSignOutClearsAndAnotherAccountChangesNothing() async throws {
        phases = [.signedIn, .signedIn]
        try await given()
        for next in [[AccountPhase.signedIn, .signedOut(reason: nil)], [.suspended]] {
            phases = next
            tokens.send(.accounts)
        }
        try await quietWindow(0.05)
        try await registered(1)
        try await core(has: [1])
        phases = []
        tokens.send(.accounts)
        try await core(has: [1], cleared: 1)
        // Once.
        for event in [PushTokens.Event.check, .accounts] { tokens.send(event) }
        try await quietWindow(0.05)
        try await core(has: [1], cleared: 1)
        phases = [.signedIn]
        tokens.send(.accounts)
        try await registered(2)
        phases = []
        tokens.send(.accounts)
        try await core(has: [1], cleared: 2)
    }

    func testATokenReportedWhileNotWantedIsClearedAtOnce() async throws {
        try await started()
        isOn = false
        push.give()
        try await core(has: [], cleared: 1)
        // Also one that nobody waits for.
        push.give(2)
        try await core(has: [], cleared: 2)
        // The permission taken away in between.
        isOn = true
        push.permitted = .denied
        push.give(3)
        try await core(has: [], cleared: 3)
    }

    func testACheckQueuedBeforeTheSwitchOffAsksNoToken() async throws {
        try await given()
        tokens.send(.check)
        isOn = false
        tokens.send(.switched)
        try await core(has: [1], cleared: 1)
        try await quietWindow(0.05)
        try await registered(1)
        // Nor one that the system was being asked about.
        isOn = true
        tokens.send(.switched)
        try await registered(2)
        let (gate, looks) = (Gate(), push.looks)
        push.holdLooks(at: gate)
        tokens.send(.check)
        try await waitUntil("the look") { push.looks == looks + 1 }
        isOn = false
        gate.open()
        try await core(has: [1], cleared: 2)
        try await registered(2)
    }

    /// The last sign-out while the system is asked for the permission.
    func testATokenIsNotGivenAfterASignOutUnderTheLook() async throws {
        try await started()
        let (gate, looks) = (Gate(), push.looks)
        push.holdLooks(at: gate)
        push.give()
        try await waitUntil("the look") { push.looks == looks + 1 }
        phases = [.signedOut(reason: nil)]
        gate.open()
        try await core(has: [], cleared: 1)
        try await registered(1)
    }

    /// The core may take its time, or fail: the phone gets nothing any more by then.
    func testThePhoneIsUnregisteredBeforeTheCoreForgets() async throws {
        try await given()
        var clears: [Int] = []
        push.onUnregister = { [core] in clears.append(core.pushClears) }
        isOn = false
        tokens.send(.switched)
        try await core(has: [1], cleared: 1)
        XCTAssertEqual(clears, [0])
    }

    func testTheTokenIsNeverInWhatTheFlowCarriesLogsOrHolds() async throws {
        let token = PushToken(FakePush.bytes())
        try await given()
        var printed = log.lines.joined()
        for value in [token, PushTokens.Event.token(token), tokens as Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertTrue(printed.contains("PushToken"))
        XCTAssertFalse(printed.lowercased().contains(FakePush.hex().prefix(8)), "in hex")
        XCTAssertFalse(printed.contains("\(FakePush.bytes().first!), "), "as bytes")
        XCTAssertFalse(printed.contains("32 bytes"), "its data")
    }

    func testAFailureSaysSoAndIsAskedAgainOnReturn() async throws {
        try await started()
        push.fail()
        try await waitUntil("told") { failures == [true] }
        // No timer.
        try await quietWindow(0.05)
        try await registered(1)
        tokens.send(.check)
        try await registered(2)
        XCTAssertEqual(failures, [true])
        push.give()
        try await core(has: [1])
        try await waitUntil("over") { failures == [true, false] }
        push.fail()
        try await waitUntil("again") { failures.count == 3 }
        isOn = false
        tokens.send(.switched)
        try await waitUntil("over") { failures == [true, false, true, false] }
        // Late: nobody wants one.
        push.fail()
        try await quietWindow(0.05)
        XCTAssertEqual(failures.count, 4)
        try await core(has: [1], cleared: 1)
    }

    func testATokenThatComesBeforeTheAccountsAreKnownIsAskedForAgain() async throws {
        try await given()
        phases = [.restoring]
        push.give(2)
        try await quietWindow(0.05)
        try await core(has: [1])
        phases = [.signedIn]
        tokens.send(.accounts)
        try await registered(2)
        push.give(2)
        try await core(has: [1, 2])
    }

    func testNothingHappensAfterTheEnd() async throws {
        try await started()
        let (gate, looks) = (Gate(), push.looks)
        push.holdLooks(at: gate)
        tokens.send(.check)
        try await waitUntil("the look") { push.looks == looks + 1 }
        push.give()
        isOn = false
        tokens.send(.switched)
        tokens.close()
        gate.open()
        push.give(2)
        push.fail()
        tokens.send(.check)
        try await quietWindow(0.05)
        try await core(has: [])
        try await registered(1)
        XCTAssertEqual(push.looks, looks + 1)
        XCTAssertEqual(failures, [])
        let held = FakeLife.Weak(object: tokens)
        tokens = nil
        try await waitUntil("its task has ended") { held.object == nil }
    }

    func testAnErrorEndsOnlyItsEvent() async throws {
        try await started()
        core.failPush(with: FfiError.InvalidArgument(reason: "app name"))
        push.give()
        try await waitUntil("told") { log.lines == ["push token not given: invalidArgument"] }
        // It is not given: another account asks again.
        tokens.send(.accounts)
        try await registered(2)
        core.failPush(with: nil)
        push.give(2)
        try await core(has: [2])
        core.failPush(with: NoFfiError())
        isOn = false
        tokens.send(.switched)
        try await waitUntil("unregistered all the same") { push.unregistered == 1 }
        try await waitUntil("told") { log.lines.last == "push token not cleared: NoFfiError" }
        core.failPush(with: nil)
        isOn = true
        tokens.send(.switched)
        try await registered(3)
        XCTAssertFalse(log.lines.contains { $0.contains("app") }, "the words of an error")
    }
}
