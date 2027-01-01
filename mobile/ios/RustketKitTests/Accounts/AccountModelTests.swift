import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class AccountModelTests: XCTestCase {
    private let account = FakeAccount()
    private let log = FakeLog()
    private let tracker = CallTracker()
    private var told: [LocalizedText] = []
    private var notices: [AccountNotice] = []
    /// The phases as they were shown when the model said so.
    private var shown: [AccountPhase] = []
    private weak var made: AccountModel?

    private func model() -> AccountModel {
        let log = log
        let model = AccountModel(
            calls: account, tracker: tracker, browser: .none,
            onShow: { if let made = self.made { self.shown.append(made.state.phase) } },
            onSignedIn: {},
            onNotice: { self.notices.append($0) }, onLink: { _, _ in }, tell: { self.told.append($0) },
            log: { log.write($0) })
        made = model
        return model
    }

    func testItStartsWithWhatTheAccountShows() async throws {
        account.set(Records.state(4, phase: .suspended))
        account.set(Records.list(3))
        let model = model()
        defer { model.close() }
        XCTAssertEqual(model.id, "a")
        XCTAssertEqual(model.info, Records.info())
        XCTAssertEqual(model.state.phase, .suspended)
        XCTAssertEqual(model.rooms.latest.revision, 3)
        // The first state and list count for the order too.
        try account.observer?.onState(state: Records.state(3))
        try account.observer?.onRoomList(list: Records.list(2, loaded: true))
        try await quietWindow(0.1)
        XCTAssertEqual(model.rooms.latest.revision, 3)
        account.set(Records.list(5, loaded: true))
        try account.observer?.onRoomList(list: account.roomList())
        try await waitUntil("the list") { model.rooms.latest.loaded }
        XCTAssertEqual(model.state.revision, 4)
    }

    func testAStateBringsTheInfoAgain() async throws {
        let model = model()
        defer { model.close() }
        account.set(Records.info(username: "alice", version: "8.9.1"))
        account.set(Records.state(2, phase: .signedIn, connection: .online))
        try account.publish()
        try await waitUntil("the state") { model.state.phase == .signedIn }
        XCTAssertEqual(model.info.serverVersion, "8.9.1")
        XCTAssertEqual(model.state.connection, .online)
        // A server that is gone has an empty info.
        account.set(
            AccountInfo(serverId: "a", url: "", name: "", username: nil, signedIn: false, serverVersion: nil))
        account.set(Records.state(3))
        try account.publish()
        try await waitUntil("the next state") { model.state.revision == 3 }
        XCTAssertEqual(model.info.name, "Server a")
    }

    /// The countdown to the next attempt starts with a new state, not with the same one read again.
    func testTheTimeOfAStateIsThatOfItsFirstShowing() async throws {
        let model = model()
        defer { model.close() }
        let first = model.stateSince
        XCTAssertLessThanOrEqual(first, .now)
        account.onCode { _ in .signedIn }
        await model.login.submitCode("123456")
        XCTAssertEqual(account.calls.last, "code")
        XCTAssertEqual(model.stateSince, first)
        account.set(Records.state(2))
        try account.publish()
        try await waitUntil("the state") { model.state.revision == 2 }
        XCTAssertGreaterThan(model.stateSince, first)
    }

    func testSignOut() async throws {
        let account = account
        let model = model()
        defer { model.close() }
        account.move(to: .signedIn)
        await model.signOut()
        XCTAssertEqual(told, [])
        XCTAssertEqual(model.state.phase, .signedOut(reason: nil))
        // Signed out here, not confirmed by the server: not the network's error.
        account.move(to: .signedIn)
        account.onLogout {
            account.move(to: .signedOut(reason: nil))
            throw FfiError.Timeout
        }
        await model.signOut()
        XCTAssertEqual(told, [L10n.app_revoke_failed])
        XCTAssertEqual(model.state.phase, .signedOut(reason: nil))
        XCTAssertFalse(model.signingOut)
        // Signed out already: refused before anything was done.
        account.onLogout { throw FfiError.NotSignedIn }
        await model.signOut()
        XCTAssertEqual(told.count, 1)
        XCTAssertEqual(account.calls.filter { $0.hasPrefix("logout") }, ["logout", "logout", "logout"])
        XCTAssertEqual(log.lines, ["sign-out not confirmed: timeout", "sign-out not confirmed: notSignedIn"])
    }

    func testOneSignOutAtATime() async throws {
        let account = account
        let model = model()
        defer { model.close() }
        let gate = Gate()
        account.onLogout {
            await gate.pass()
            throw FfiError.Network(reason: "x")
        }
        let run = Task { await model.signOut() }
        try await waitUntil("the sign-out") { account.calls.contains("logout") }
        XCTAssertTrue(model.signingOut)
        try await FakeLife.returns("the second") { await model.signOut() }
        XCTAssertEqual(told, [])
        gate.open()
        try await FakeLife.returns("signed out") { await run.value }
        XCTAssertEqual(told, [L10n.app_revoke_failed])
        XCTAssertFalse(model.signingOut)
        XCTAssertEqual(account.calls.filter { $0 == "logout" }.count, 1)
    }

    /// The server ended the session while the sign-out was asked for, and the person signed in again.
    func testAnOldSignOutLeavesALaterOnesFlagAlone() async throws {
        let account = account
        account.move(to: .signedIn)
        let model = model()
        defer { model.close() }
        let (first, second) = (Gate(), Gate())
        account.onLogout {
            await first.pass()
            throw FfiError.Timeout
        }
        let old = Task { await model.signOut() }
        try await waitUntil("the sign-out") { account.calls.filter { $0 == "logout" }.count == 1 }
        account.move(to: .signedOut(reason: .forceLogout))
        try account.publish()
        try await waitUntil("signed out") { model.state.phase == .signedOut(reason: .forceLogout) }
        XCTAssertFalse(model.signingOut)
        XCTAssertEqual(shown.last, .signedOut(reason: .forceLogout))

        account.move(to: .signedIn)
        try account.publish()
        try await waitUntil("signed in again") { model.state.phase == .signedIn }
        account.onLogout {
            await second.pass()
            account.move(to: .signedOut(reason: nil))
        }
        let later = Task { await model.signOut() }
        try await waitUntil("the later sign-out") { account.calls.filter { $0 == "logout" }.count == 2 }
        XCTAssertTrue(model.signingOut)
        first.open()
        try await FakeLife.returns("the old call") { await old.value }
        XCTAssertTrue(model.signingOut)
        // Its sentence is told all the same.
        XCTAssertEqual(told, [L10n.app_revoke_failed])
        second.open()
        try await FakeLife.returns("the later call") { await later.value }
        XCTAssertFalse(model.signingOut)
        XCTAssertEqual(told.count, 1)
    }

    func testANoticeComesAfterItsState() async throws {
        let model = model()
        defer { model.close() }
        account.set(Records.state(2, phase: .signedOut(reason: .forceLogout)))
        try account.notify(.signedOut(reason: .forceLogout))
        try await waitUntil("the notice") { !notices.isEmpty }
        XCTAssertEqual(notices, [.signedOut(reason: .forceLogout)])
        XCTAssertEqual(model.state.phase, .signedOut(reason: .forceLogout))
    }

    func testNothingAfterClose() async throws {
        let account = account
        let model = model()
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            account.move(to: .signedIn)
            throw FfiError.Timeout
        }
        account.onMail { await gate.pass() }
        account.onLogout {
            await gate.pass()
            throw FfiError.Timeout
        }
        let late = [
            Task { await model.login.signIn(user: "alice", password: "pw") }, Task { await model.login.resendCode() },
            Task { await model.signOut() },
        ]
        try await waitUntil("the calls") { Set(account.calls).isSuperset(of: ["login", "mail", "logout"]) }
        model.close()
        XCTAssertNil(account.observer)
        let calls = account.calls
        let reads = account.reads
        gate.open()
        for task in late {
            try await FakeLife.returns("the late answer") { await task.value }
        }
        XCTAssertEqual(model.state.revision, 1)
        XCTAssertNil(model.login.error)
        XCTAssertEqual(model.login.tries, 0)
        XCTAssertEqual(model.login.inFlight, 1)
        XCTAssertTrue(model.login.resending)
        XCTAssertTrue(model.signingOut)
        XCTAssertEqual(told, [])

        await model.login.signIn(user: "bob", password: "pw")
        await model.login.submitCode("123456")
        await model.login.resendCode()
        await model.login.reloadOptions()
        model.login.cancel()
        await model.signOut()
        model.reconnect()
        let error = await failure { try await model.pendingPassphrase() }
        XCTAssertNotNil(error)
        model.close()
        XCTAssertEqual(account.calls, calls)
        XCTAssertEqual(account.reads, reads)
    }

    func testCloseLetsTheAccountGo() async throws {
        for isRemoved in [false, true] {
            var account: FakeAccount? = FakeAccount()
            let held = FakeLife.Weak(object: account)
            let model = AccountModel(calls: try XCTUnwrap(account), tracker: tracker, log: { _ in })
            account = nil
            await model.login.signIn(user: "alice", password: "pw")
            XCTAssertNotNil(held.object)
            model.close(isRemoved: isRemoved)
            try await waitUntil("the account is let go, removed: \(isRemoved)") { held.object == nil }
            XCTAssertEqual(model.state.phase, .signedIn)
        }
    }

    func testTheModelIsNotHeldByItsClosures() async throws {
        var model: AccountModel? = model()
        let held = FakeLife.Weak(object: model)
        model?.close()
        model = nil
        try await waitUntil("the model gone") { held.object == nil }
    }

    func testNoSecretInAPrintedModelOrALogLine() async throws {
        let secrets = ["pw-7Hq2", "918273", "alice", "carol", "example.com"]
        account.set(Records.state(login: Records.login(prompt: Records.prompt())))
        let model = model()
        defer { model.close() }
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            throw FfiError.Unauthorized(rejection: .invalidCredentials)
        }
        let run = Task { await model.login.signIn(user: "alice", password: "pw-7Hq2") }
        try await waitUntil("the sign-in") { account.signIns.count == 1 }
        XCTAssertEqual(secrets.filter(printed(model).contains).count, 0)
        gate.open()
        try await FakeLife.returns("the sign-in") { await run.value }
        account.onCode { _ in throw FfiError.TwoFactorInvalid }
        await model.login.submitCode("918273")
        XCTAssertEqual(secrets.filter(printed(model).contains).count, 0)
        XCTAssertEqual(log.lines, ["sign-in failed: unauthorized", "code not accepted: twoFactorInvalid"])
    }

    private func printed(_ model: AccountModel) -> String {
        var text = "\(model)" + String(reflecting: model) + "\(model.login)" + String(reflecting: model.login)
        dump(model, to: &text)
        dump(model.login, to: &text)
        return text
    }
}
