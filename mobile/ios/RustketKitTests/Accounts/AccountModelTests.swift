import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class AccountModelTests: XCTestCase {
    private let account = FakeAccount()
    private let log = FakeLog()
    private let tracker = CallTracker()

    private func model() -> AccountModel {
        let log = log
        return AccountModel(calls: account, tracker: tracker, log: { log.write($0) })
    }

    private nonisolated static let refused = FfiError.Unauthorized(rejection: .invalidCredentials)
    private nonisolated static let appError = LocalizedText(key: "app.error", args: [])

    func testItStartsWithWhatTheAccountShows() async throws {
        account.set(Records.state(4, phase: .restoring, login: Records.login(options: nil)))
        account.set(Records.list(3))
        let model = model()
        defer { model.close() }
        XCTAssertEqual(model.id, "a")
        XCTAssertEqual(model.info, Records.info())
        XCTAssertEqual(model.state.phase, .restoring)
        XCTAssertEqual(model.roomList.revision, 3)
        XCTAssertFalse(model.canSignIn)
        // The first state and list count for the order too.
        try account.observer?.onState(state: Records.state(3))
        try account.observer?.onRoomList(list: Records.list(2, loaded: true))
        try await quietWindow(0.1)
        XCTAssertEqual(model.roomList.revision, 3)
        account.set(Records.list(5, loaded: true))
        try account.observer?.onRoomList(list: account.roomList())
        try await waitUntil("the list") { model.roomList.loaded }
        XCTAssertEqual(model.state.revision, 4)
    }

    func testAStateBringsTheInfoAgain() async throws {
        let model = model()
        defer { model.close() }
        XCTAssertTrue(model.canSignIn)
        account.set(Records.info(username: "alice", version: "8.9.1"))
        account.set(Records.state(2, phase: .signedIn, connection: .online))
        try account.publish()
        try await waitUntil("the state") { model.state.phase == .signedIn }
        XCTAssertEqual(model.info.serverVersion, "8.9.1")
        XCTAssertEqual(model.state.connection, .online)
        XCTAssertFalse(model.canSignIn)
        // A server that is gone has an empty info.
        account.set(
            AccountInfo(serverId: "a", url: "", name: "", username: nil, signedIn: false, serverVersion: nil))
        account.set(Records.state(3))
        try account.publish()
        try await waitUntil("the next state") { model.state.revision == 3 }
        XCTAssertEqual(model.info.name, "Server a")
    }

    func testTheStateShowsTheSignInWhenItReturns() async throws {
        let model = model()
        defer { model.close() }
        // The fake tells its observer nothing by itself.
        await model.signIn(user: "alice", password: "secret-pw")
        XCTAssertEqual(model.state.phase, .signedIn)
        XCTAssertFalse(model.signingIn)
        XCTAssertNil(model.signInError)
        XCTAssertEqual(account.signIns, ["alice"])
    }

    func testAFailedSignInAlsoReadsTheState() async throws {
        let account = account
        let model = model()
        defer { model.close() }
        account.onLogin { _, _ in
            account.move(to: .signedOut(reason: .rejected))
            throw Self.refused
        }
        await model.signIn(user: "alice", password: "wrong")
        XCTAssertEqual(model.state.phase, .signedOut(reason: .rejected))
    }

    func testTheErrorOfASignIn() async throws {
        let model = model()
        defer { model.close() }
        let errors: [(any Error, LocalizedText?)] = [
            (Self.refused, Sentences.text(Self.refused)),
            (FfiError.Cancelled, nil),
            (NoFfiError(), Self.appError),
        ]
        for (error, sentence) in errors {
            account.onLogin { _, password in
                XCTAssertEqual(password, "secret-pw")
                throw error
            }
            await model.signIn(user: "alice", password: "secret-pw")
            XCTAssertEqual(model.signInError, sentence, "\(type(of: error))")
            XCTAssertFalse(model.signingIn)
        }
        // A new sign-in clears the error at once.
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            return .signedIn
        }
        let next = Task { await model.signIn(user: "alice", password: "secret-pw") }
        try await waitUntil("the fourth sign-in") { account.signIns.count == 4 }
        XCTAssertNil(model.signInError)
        XCTAssertTrue(model.signingIn)
        gate.open()
        try await FakeLife.returns("the fourth sign-in") { await next.value }
        XCTAssertFalse(model.signingIn)
    }

    func testOneSignInAtATime() async throws {
        let model = model()
        defer { model.close() }
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            throw Self.refused
        }
        let run = Task { await model.signIn(user: "alice", password: "pw") }
        try await waitUntil("the sign-in") { account.signIns.count == 1 }
        try await FakeLife.returns("the second") { await model.signIn(user: "bob", password: "pw") }
        XCTAssertTrue(model.signingIn)
        gate.open()
        try await FakeLife.returns("the sign-in") { await run.value }
        XCTAssertEqual(account.signIns, ["alice"])
        XCTAssertNotNil(model.signInError)
        XCTAssertFalse(model.signingIn)
    }

    func testTheErrorGoesOnceTheAccountIsSignedIn() async throws {
        let account = account
        let model = model()
        defer { model.close() }
        account.onLogin { _, _ in throw Self.refused }
        await model.signIn(user: "alice", password: "wrong")
        XCTAssertNotNil(model.signInError)
        // Another state keeps it.
        account.set(Records.state(2))
        try account.publish()
        try await waitUntil("the state") { model.state.revision == 2 }
        XCTAssertNotNil(model.signInError)
        account.set(Records.state(3, phase: .signedIn))
        try account.publish()
        try await waitUntil("signed in") { model.state.phase == .signedIn }
        XCTAssertNil(model.signInError)
        // Also when the call itself failed and the account is signed in all the same.
        account.move(to: .signedOut(reason: nil))
        account.onLogin { _, _ in
            account.move(to: .signedIn)
            throw Self.refused
        }
        await model.signIn(user: "alice", password: "pw")
        XCTAssertNil(model.signInError)
    }

    func testSignOut() async throws {
        let account = account
        let model = model()
        defer { model.close() }
        account.onLogin { _, _ in throw Self.refused }
        await model.signIn(user: "alice", password: "wrong")
        XCTAssertNotNil(model.signInError)
        account.move(to: .signedIn)
        let confirmed = await model.signOut()
        XCTAssertNil(confirmed)
        XCTAssertNil(model.signInError)
        XCTAssertEqual(model.state.phase, .signedOut(reason: nil))
        // Signed out here, not confirmed by the server: not the network's error.
        account.move(to: .signedIn)
        account.onLogout {
            account.move(to: .signedOut(reason: nil))
            throw FfiError.Timeout
        }
        let told = await model.signOut()
        XCTAssertEqual(told, L10n.app_revoke_failed)
        XCTAssertEqual(model.state.phase, .signedOut(reason: nil))
        XCTAssertFalse(model.signingOut)
        XCTAssertEqual(account.calls.filter { $0.hasPrefix("logout") }, ["logout", "logout"])
        XCTAssertEqual(log.lines, ["sign-in failed: unauthorized", "sign-out not confirmed: timeout"])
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
        let second = FakeLife.Outcome { await model.signOut() }
        try await waitUntil("the second") { second.value != nil }
        XCTAssertEqual(second.value, .some(nil))
        gate.open()
        let told = FakeLife.Outcome { await run.value }
        try await waitUntil("signed out") { told.value != nil }
        XCTAssertEqual(told.value, L10n.app_revoke_failed)
        XCTAssertFalse(model.signingOut)
        XCTAssertEqual(account.calls.filter { $0 == "logout" }.count, 1)
    }

    func testReloadingTheLoginOptions() async throws {
        let account = account
        account.set(Records.state(1, login: Records.login(options: nil)))
        let model = model()
        defer { model.close() }
        account.onReload {
            account.set(
                Records.state(2, login: Records.login(options: nil, error: ErrorInfo(kind: .timeout, reason: nil))))
            throw FfiError.Timeout
        }
        await model.reloadLoginOptions()
        XCTAssertNotNil(model.state.login?.optionsError)
        XCTAssertNil(model.signInError)
        account.onReload {
            account.set(Records.state(3))
            return Records.options
        }
        await model.reloadLoginOptions()
        XCTAssertTrue(model.canSignIn)
        XCTAssertEqual(log.lines, ["login options not loaded: timeout"])
        model.reconnect()
        XCTAssertEqual(account.calls, ["setObserver", "reload", "reload", "reconnect"])
    }

    func testTheNewestHundredNoticesAreKept() async throws {
        let model = model()
        defer { model.close() }
        for number in 0..<130 {
            try account.notify(Records.notice(number))
        }
        try await waitUntil("the last notice") { model.notices.last?.notice == Records.notice(129) }
        XCTAssertEqual(model.notices.map(\.notice), (30..<130).map(Records.notice))
        XCTAssertEqual(Set(model.notices.map(\.id)).count, 100)
        model.dismissNotice(model.notices[1].id)
        XCTAssertEqual(model.notices.count, 99)
        XCTAssertFalse(model.notices.contains { $0.notice == Records.notice(31) })
        // An id is not given twice.
        try account.notify(Records.notice(130))
        try await waitUntil("one more") { model.notices.count == 100 }
        XCTAssertEqual(Set(model.notices.map(\.id)).count, 100)
    }

    func testNothingAfterClose() async throws {
        let account = account
        let model = model()
        try account.notify(Records.notice(1))
        try await waitUntil("the notice") { model.notices.count == 1 }
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            account.move(to: .signedIn)
            throw Self.refused
        }
        let late = Task { await model.signIn(user: "alice", password: "pw") }
        try await waitUntil("the sign-in") { account.signIns.count == 1 }
        model.close()
        XCTAssertNil(account.observer)
        let calls = account.calls
        let reads = account.reads
        gate.open()
        try await FakeLife.returns("the late answer") { await late.value }
        XCTAssertEqual(model.state.revision, 1)
        XCTAssertNil(model.signInError)
        XCTAssertTrue(model.signingIn)

        await model.signIn(user: "bob", password: "pw")
        let told = await model.signOut()
        XCTAssertNil(told)
        await model.reloadLoginOptions()
        model.reconnect()
        model.dismissNotice(model.notices[0].id)
        model.close()
        XCTAssertEqual(model.notices.count, 1)
        XCTAssertEqual(account.calls, calls)
        XCTAssertEqual(account.reads, reads)
    }

    func testCloseLetsTheAccountGo() async throws {
        var account: FakeAccount? = FakeAccount()
        let held = FakeLife.Weak(object: account)
        let model = AccountModel(calls: try XCTUnwrap(account), tracker: tracker, log: { _ in })
        account = nil
        await model.signIn(user: "alice", password: "pw")
        XCTAssertNotNil(held.object)
        model.close()
        try await waitUntil("the account is let go") { held.object == nil }
        XCTAssertEqual(model.state.phase, .signedIn)
    }

    func testNoPasswordInAPrintedModelOrALogLine() async throws {
        let model = model()
        defer { model.close() }
        let password = "pw-7Hq2"
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            throw Self.refused
        }
        let run = Task { await model.signIn(user: "alice", password: password) }
        try await waitUntil("the sign-in") { account.signIns.count == 1 }
        XCTAssertFalse(printed(model).contains(password))
        gate.open()
        try await FakeLife.returns("the sign-in") { await run.value }
        let text = printed(model)
        XCTAssertFalse(text.contains(password))
        // Nor who and where.
        XCTAssertFalse(text.contains("alice"))
        XCTAssertFalse(text.contains("example.com"))
        XCTAssertEqual(log.lines, ["sign-in failed: unauthorized"])
    }

    private func printed(_ model: AccountModel) -> String {
        var text = "\(model)" + String(reflecting: model)
        dump(model, to: &text)
        return text
    }
}
