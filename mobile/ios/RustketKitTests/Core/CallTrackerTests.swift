import RustketCore
import XCTest

@testable import RustketKit

/// `AppModel.close()` rests on two things: the tracker is idle only when no call is under way, and
/// every awaited call of the models goes through it.
@MainActor
final class CallTrackerTests: XCTestCase {
    private typealias Outcome = FakeLife.Outcome

    private let tracker = CallTracker()

    func testItIsIdleOnlyWhenEveryCallHasReturned() async throws {
        try await FakeLife.returns("idle without a call") { await self.tracker.idle() }
        let gates = [Gate(), Gate()]
        let calls = gates.map { gate in
            Outcome { [tracker] in
                do {
                    try await tracker.run {
                        await gate.pass()
                        throw NoFfiError()
                    }
                } catch {
                    return error is NoFfiError
                }
                return false
            }
        }
        try await waitUntil("both under way") { tracker.running == 2 }
        let idle = [Outcome { await self.tracker.idle() }, Outcome { await self.tracker.idle() }]
        gates[0].open()
        try await waitUntil("the first back") { calls[0].value != nil }
        try await quietWindow(0.1)
        XCTAssertNil(idle[0].value)
        XCTAssertEqual(tracker.running, 1)
        gates[1].open()
        try await waitUntil("idle") { idle.allSatisfy { $0.value != nil } }
        // The error of a call goes to its caller.
        XCTAssertEqual(calls.map(\.value), [true, true])
    }

    /// While the call is held the tracker counts it, and nothing once it is back.
    private func counted(_ what: String, _ gate: Gate, begun: () -> Bool) async throws {
        try await waitUntil("\(what) begun", begun)
        XCTAssertEqual(tracker.running, 1, what)
        gate.open()
        try await waitUntil("\(what) back") { tracker.running == 0 }
    }

    func testTheCallsOfTheDriver() async throws {
        let core = FakeLife()
        let gates = (start: Gate(), secrets: Gate(), suspend: Gate())
        core.hold(.start, at: gates.start)
        core.hold(.secrets, at: gates.secrets)
        core.hold(.suspend, at: gates.suspend)
        let driver = LifecycleDriver(
            calls: core, tracker: tracker, termsPending: { false }, started: { _ in }, log: { _ in })
        defer { driver.close() }
        driver.launch()
        try await waitUntil("start") { core.calls.last == "start" }
        XCTAssertEqual(tracker.running, 1)
        gates.start.open()
        try await counted("secretsStatus", gates.secrets) { core.secretsReads == 1 }
        _ = driver.moveToBackground()
        try await counted("suspend", gates.suspend) { core.calls.last == "suspend" }
    }

    func testTheCallsOfAnAccount() async throws {
        let account = FakeAccount()
        let model = AccountModel(calls: account, tracker: tracker, log: { _ in })
        defer { model.close() }
        let gates = (login: Gate(), logout: Gate(), reload: Gate())
        account.onLogin { _, _ in
            await gates.login.pass()
            return .signedIn
        }
        account.onLogout { await gates.logout.pass() }
        account.onReload {
            await gates.reload.pass()
            return Records.options
        }
        Task { await model.login.signIn(user: "alice", password: "pw") }
        try await counted("login", gates.login) { account.calls.last == "login" }
        Task { await model.signOut() }
        try await counted("logout", gates.logout) { account.calls.last == "logout" }
        Task { await model.login.reloadOptions() }
        try await counted("reload", gates.reload) { account.calls.last == "reload" }
    }

    func testTheCallsOfACodeAndBeforeLeaving() async throws {
        let account = FakeAccount(state: Records.state(login: Records.login(prompt: Records.prompt())))
        let model = AccountModel(calls: account, tracker: tracker, log: { _ in })
        defer { model.close() }
        let gates = (code: Gate(), mail: Gate(), pending: Gate())
        account.onMail { await gates.mail.pass() }
        account.onPending {
            await gates.pending.pass()
            return false
        }
        account.onCode { _ in
            await gates.code.pass()
            return .signedIn
        }
        Task { await model.login.resendCode() }
        try await counted("mail", gates.mail) { account.calls.last == "mail" }
        Task { try? await model.pendingPassphrase() }
        try await counted("pending", gates.pending) { account.calls.last == "pending" }
        Task { await model.login.submitCode("123456") }
        try await counted("code", gates.code) { account.calls.last == "code" }
    }

    func testTheCallsOfAddServer() async throws {
        let servers = FakeServers()
        let gates = (probe: Gate(), add: Gate())
        servers.onProbe { _ in
            await gates.probe.pass()
            return FakeCandidate()
        }
        servers.onAdd { _ in
            await gates.add.pass()
            return FakeAccount()
        }
        let model = AddServerModel(calls: servers, tracker: tracker, added: { _ in }, log: { _ in })
        defer { model.close() }
        model.setAddress("https://chat.example.com")
        model.probe()
        try await counted("probe", gates.probe) { servers.probed.count == 1 }
        try await waitUntil("found") { if case .found = model.phase { true } else { false } }
        model.add()
        try await counted("add", gates.add) { servers.added.count == 1 }
    }

    func testTheAcceptanceOfTheTerms() async throws {
        let core = FakeCore(pending: true)
        let gate = Gate()
        core.holdTerms(at: gate)
        let model = TermsModel(
            calls: core, tracker: tracker, untilStarted: { true }, accepted: {}, log: { _ in })
        defer { model.close() }
        model.accept()
        try await counted("acceptTerms", gate) { core.termsSaves == 1 }
    }
}
