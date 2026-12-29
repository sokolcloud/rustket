import RustketCore
import XCTest

@testable import RustketKit

/// What is said when a server may go on sending notifications, what a removal does before it, and the number on the
/// icon of a whole app.
@MainActor
final class PushLeavingTests: XCTestCase {
    private let account = FakeAccount("a")
    private let push = FakePush()
    private let clock = ManualClock()
    private let log = FakeLog()
    private var core: FakeCore!
    private var app: AppModel!

    private func start(
        _ status: PushStatus = .registered, phase: AccountPhase = .signedIn, unread: UInt64 = 3, isOn: Bool = true
    ) async throws {
        if let app { try await closeInTime(app) }
        let revision = account.state().revision + 1
        account.set(
            Records.state(revision, id: "a", phase: phase, connection: .online, user: "user-a", push: status))
        account.set(Records.list(revision, loaded: true, unread: unread, caughtUp: true))
        core = FakeCore([account])
        core.setNotifications(isOn)
        let log = log
        app = AppModel(core: core, clock: clock.model, push: push, pushName: "app", log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") {
            app.screen == .home(id: "a") && app.push.permission != nil && app.push.isOn != nil
        }
    }

    override func tearDown() async throws {
        if let app { try await closeInTime(app) }
        app = nil
    }

    private func loggedOut() { account.move(to: .signedOut(reason: nil)) }

    private func remove() async throws {
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
    }

    private func said() -> [String] {
        var said: [String] = []
        while let message = app.messages.current {
            said.append(message.text.key ?? "")
            app.messages.close(message.id)
        }
        return said
    }

    func testAnUnconfirmedSignOutSaysOneOfTheTwo() async throws {
        let (come, failed) = (L10n.mobile_push_may_still_come.key ?? "", L10n.app_revoke_failed.key ?? "")
        let account = account
        account.onLogout {
            account.move(to: .signedOut(reason: nil))
            throw FfiError.Timeout
        }
        for (status, isOn, permission, sentence) in [
            (.registered, true, .granted, come), (.waiting, true, .granted, come), (.failed, true, .granted, come),
            (.noToken, true, .granted, failed), (.serverOff, true, .granted, failed),
            (.registered, false, .granted, failed), (.registered, true, .denied, failed),
        ] as [(PushStatus, Bool, PushPermission, String)] {
            push.permitted = permission
            try await start(status, isOn: isOn)
            await app.accounts[0].signOut()
            XCTAssertEqual(said(), [sentence], "\(status) \(isOn) \(permission)")
        }
    }

    func testAConfirmedOneSaysNothing() async throws {
        try await start()
        await app.accounts[0].signOut()
        XCTAssertEqual(said(), [])
    }

    func testARemovalSignsOutFirst() async throws {
        try await start()
        let (account, core) = (account, core!)
        let removed = FakeLog()
        account.onLogout {
            removed.write("logout, removals: \(core.removals.count)")
            account.move(to: .signedOut(reason: nil))
        }
        try await remove()
        try await waitUntil("removed") { app.accounts.isEmpty }
        XCTAssertEqual(removed.lines, ["logout, removals: 0"])
        XCTAssertEqual(core.removals, ["a"])
        XCTAssertEqual(said(), [])
        XCTAssertFalse(clock.waits.contains(AccountModel.patience))
    }

    /// Ten seconds, and the row says all the while that it is being removed.
    func testARemovalWaitsForASilentServerOnlySoLong() async throws {
        let gate = Gate()
        account.onLogout { await gate.pass() }
        try await start()
        try await remove()
        try await waitUntil("the wait") { clock.waits.contains(.seconds(10)) }
        clock.advance(by: .seconds(10) - .milliseconds(1))
        try await quietWindow(0.05)
        XCTAssertEqual(app.removing, ["a"])
        XCTAssertEqual(core.removals, [])
        clock.advance(by: .milliseconds(1))
        try await waitUntil("removed") { app.accounts.isEmpty }
        XCTAssertEqual(said(), [L10n.mobile_push_may_still_come.key ?? ""])
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(said(), [])
    }

    func testAnUnconfirmedRemovalSaysItOnceAndOnlyWhereItIsTrue() async throws {
        account.onLogout { throw FfiError.Timeout }
        try await start(.registered)
        try await remove()
        try await waitUntil("removed") { app.accounts.isEmpty }
        XCTAssertEqual(said(), [L10n.mobile_push_may_still_come.key ?? ""])
        for (status, isOn) in [(PushStatus.noToken, true), (.registered, false)] {
            try await start(status, isOn: isOn)
            try await remove()
            try await waitUntil("removed") { app.accounts.isEmpty }
            XCTAssertEqual(said(), [], "\(status) \(isOn)")
        }
    }

    /// The person stays at the sign-in, with the sentence of the removal alone.
    func testARemovalThatFailsAfterTheSignOut() async throws {
        let account = account
        account.onLogout {
            account.move(to: .signedOut(reason: nil))
            throw FfiError.Timeout
        }
        try await start()
        core.onRemove { throw FfiError.Timeout }
        try await remove()
        try await waitUntil("refused") { core.removals == ["a"] && app.removing.isEmpty }
        try account.publish()
        try await waitUntil("the sign-in") { app.screen == .login(id: "a") }
        XCTAssertEqual(said(), [Sentences.told(FfiError.Timeout)?.key ?? ""])
    }

    /// The sentence that the failure stood in the way of comes with the removal that works, and once only.
    func testAfterAFailedRemovalTheNextOneSaysIt() async throws {
        let account = account
        account.onLogout {
            account.move(to: .signedOut(reason: nil))
            throw FfiError.Timeout
        }
        try await start()
        core.onRemove { throw FfiError.Timeout }
        try await remove()
        try await waitUntil("refused") { core.removals == ["a"] && app.removing.isEmpty }
        try account.publish()
        try await waitUntil("the sign-in") { app.screen == .login(id: "a") }
        XCTAssertEqual(said().count, 1)
        core.onRemove {}
        try await remove()
        try await waitUntil("removed") { app.accounts.isEmpty }
        XCTAssertEqual(said(), [L10n.mobile_push_may_still_come.key ?? ""])
        XCTAssertEqual(account.calls.filter { $0 == "logout" }.count, 1)
    }

    /// The core shows the sign-out before the server has answered.
    private func signsOutSlowly(_ gate: Gate, _ error: FfiError?) {
        let account = account
        account.onLogout {
            if case .signedOut = account.state().phase { throw FfiError.NotSignedIn }
            account.move(to: .signedOut(reason: nil))
            try account.publish()
            await gate.pass()
            if let error { throw error }
        }
    }

    /// "Remove workspace" at the sign-in that is there at once: both wait for the one answer.
    func testARemovalDuringASignOutWaitsForItsAnswer() async throws {
        for (error, sentences) in [(FfiError.Timeout, [L10n.mobile_push_may_still_come.key ?? ""]), (nil, [])] {
            let gate = Gate()
            signsOutSlowly(gate, error)
            try await start()
            let model = app.accounts[0]
            let end = FakeLife.Outcome { await model.signOut() }
            try await waitUntil("the sign-in") { app.screen == .login(id: "a") }
            try await remove()
            try await waitUntil("the wait") { clock.waits.contains(AccountModel.patience) }
            XCTAssertEqual(core.removals, [])
            gate.open()
            try await waitUntil("removed") { app.accounts.isEmpty && end.value != nil }
            XCTAssertEqual(said(), sentences)
        }
        XCTAssertEqual(account.calls.filter { $0 == "logout" }.count, 2)
    }

    /// Whoever has signed in again meanwhile is signed out as well: the old answer says nothing of them.
    func testARemovalAfterANewSignInSignsOutAnew() async throws {
        let gate = Gate()
        signsOutSlowly(gate, .Timeout)
        try await start()
        let (account, model) = (account, app.accounts[0])
        let end = FakeLife.Outcome { await model.signOut() }
        try await waitUntil("the sign-in") { app.screen == .login(id: "a") }
        account.set(
            Records.state(50, id: "a", phase: .signedIn, connection: .online, user: "user-a", push: .registered))
        try account.publish()
        try await waitUntil("signed in") { app.screen == .home(id: "a") }
        account.onLogout { account.move(to: .signedOut(reason: nil)) }
        try await remove()
        try await waitUntil("removed") { app.accounts.isEmpty }
        XCTAssertEqual(account.calls.filter { $0 == "logout" }.count, 2)
        XCTAssertEqual(said(), [])
        gate.open()
        try await waitUntil("the end") { end.value != nil }
        XCTAssertEqual(said(), [])
    }

    /// The core ended the session before it heard of the removal: nothing was left to confirm.
    func testARemovalWhereNobodyWasSignedInAnyMoreSaysNothing() async throws {
        account.onLogout { throw FfiError.NotSignedIn }
        try await start()
        try await remove()
        try await waitUntil("removed") { app.accounts.isEmpty }
        XCTAssertEqual(said(), [])
    }

    func testWhoIsSignedOutIsRemovedWithoutASignOut() async throws {
        account.set(Records.state(9, id: "a"))
        core = FakeCore([account])
        app = AppModel(core: core, clock: clock.model, push: push, pushName: "app", log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .login(id: "a") }
        try await remove()
        try await waitUntil("removed") { app.accounts.isEmpty }
        XCTAssertFalse(account.calls.contains("logout"))
    }

    func testTheEndDuringTheWait() async throws {
        let gate = Gate()
        account.onLogout { await gate.pass() }
        try await start()
        try await remove()
        try await waitUntil("the wait") { clock.waits.contains(.seconds(10)) }
        let end = FakeLife.Outcome { [app] in await app!.close() }
        try await quietWindow(0.05)
        XCTAssertNil(end.value, "the call is waited for")
        gate.open()
        try await waitUntil("the end") { end.value != nil }
        try await closeInTime(app)
        try await quietWindow(0.05)
        XCTAssertEqual(core.removals, [])
        XCTAssertNil(app.messages.current)
    }

    // The number

    /// The number follows the lists, whatever they are filtered by, and a sign-out at once.
    func testTheNumberFollowsTheAccount() async throws {
        try await start()
        try await waitUntil("the number") { push.badges.last == 3 }
        account.set(Records.list(50, loaded: true, filter: "x", unread: 5, caughtUp: true))
        try account.publish()
        try await waitUntil("the number") { push.badges.last == 5 }
        let account = account
        account.onLogout { account.move(to: .signedOut(reason: nil)) }
        await app.accounts[0].signOut()
        try await waitUntil("none") { push.badges.last == 0 }
        XCTAssertEqual(push.badges, [3, 5, 0])
    }

    func testTheSwitchOffTakesTheNumberAndTheNotifications() async throws {
        try await start()
        try await waitUntil("the number") { push.badges.last == 3 }
        push.shelf = [DeliveredPush(id: "1", date: .now, userInfo: "x")]
        app.push.set(on: false)
        try await waitUntil("nothing") { push.badges.last == 0 && push.shelf.isEmpty }
    }

    func testNoNumberWithoutThePermission() async throws {
        push.permitted = .denied
        try await start()
        try await quietWindow(0.05)
        XCTAssertEqual(push.settings, 0)
        push.permitted = .granted
        app.push.check()
        try await waitUntil("the number") { push.badges == [3] }
    }

    /// The background time lasts until the number is there.
    func testTheBackgroundWaitsForTheNumber() async throws {
        let gate = Gate()
        push.holdBadges(at: gate)
        try await start()
        try await waitUntil("under way") { push.settings == 1 }
        let move = app.scene(.background)
        let end = FakeLife.Outcome { await move?.value }
        try await quietWindow(0.1)
        XCTAssertNil(end.value)
        gate.open()
        try await waitUntil("the end") { end.value != nil }
        XCTAssertEqual(push.badges, [3])
    }

    func testAnAppThatIsClosedDoesNotWaitForTheNumber() async throws {
        let gate = Gate()
        push.holdBadges(at: gate)
        try await start()
        try await waitUntil("under way") { push.settings == 1 }
        try await closeInTime(app)
        gate.open()
        account.set(Records.list(60, loaded: true, unread: 8, caughtUp: true))
        try? account.publish()
        try await quietWindow(0.05)
        XCTAssertEqual(push.settings, 1)
    }
}
