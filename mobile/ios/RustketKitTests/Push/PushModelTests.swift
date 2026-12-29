import RustketCore
import XCTest

@testable import RustketKit

/// The switch, the permission and the build's name.
@MainActor
final class PushModelTests: XCTestCase {
    private let core = FakeCore([FakeAccount("a", state: Records.state(phase: .signedIn))])
    private let push = FakePush()

    /// Its first move to the front is over before the core has started: a look that came later would ask for a token
    /// once more. `start`: the caller lets the core start.
    private func launched(
        push: FakePush?, name: String? = "app.sandbox", start: Gate? = nil
    ) async throws -> AppModel {
        let gate = start ?? Gate()
        core.life.hold(.start, at: gate)
        let app = AppModel(core: core, push: push, pushName: name, log: { _ in })
        app.launch()
        app.scene(.active)
        if app.push.isInBuild { try await waitUntil("the first look") { app.push.permission != nil } }
        if start == nil { gate.open() }
        return app
    }

    func testTheNameSaysTheEnvironment() async {
        let bundle = "io.github.sokolcloud.rustket"
        XCTAssertEqual(PushEnvironment.name(bundle: bundle, word: "development"), "\(bundle).sandbox")
        XCTAssertEqual(PushEnvironment.name(bundle: bundle, word: "production"), bundle)
        for word in ["", "Production", "$(APS_ENVIRONMENT)", nil] {
            XCTAssertNil(PushEnvironment.name(bundle: bundle, word: word), word ?? "none")
        }
        for bundle in ["", nil] { XCTAssertNil(PushEnvironment.name(bundle: bundle, word: "production")) }
    }

    func testTheSwitchIsReadAfterTheStartAndLasts() async throws {
        let gate = Gate()
        core.setNotifications(false)
        let app = try await launched(push: push, start: gate)
        app.push.set(on: true)
        try await quietWindow(0.05)
        XCTAssertNil(app.push.isOn)
        XCTAssertEqual(push.registered + push.unregistered, 0)
        gate.open()
        // The start is over too: it found the switch off.
        try await waitUntil("read") { app.push.isOn != nil && push.unregistered == 1 }
        XCTAssertEqual(app.push.isOn, false)
        XCTAssertEqual(core.savedNotifications, [], "a tap before it was read")
        app.push.set(on: true)
        XCTAssertEqual(app.push.isOn, true)
        try await waitUntil("saved and asked for") { push.registered == 1 }
        XCTAssertEqual(core.savedNotifications, [true])
        try await closeInTime(app)
        app.push.set(on: false)
        try await quietWindow(0.05)
        XCTAssertEqual(core.savedNotifications, [true])
        // Another process.
        let next = try await launched(push: push)
        try await waitUntil("read") { next.push.isOn == true }
        try await closeInTime(next)
    }

    func testOfABurstTheLastIsWritten() async throws {
        core.set(.russian)
        let app = try await launched(push: push)
        try await waitUntil("asked for") { push.registered == 1 }
        let busy = Busy()
        core.onSettings { busy.enter() }
        app.push.set(on: false)
        try await waitUntil("the first write") { busy.entered == 1 }
        for on in [true, false, true] { app.push.set(on: on) }
        busy.open()
        try await waitUntil("written") { core.savedNotifications.count == 2 }
        try await quietWindow(0.05)
        XCTAssertEqual(core.savedNotifications, [false, true])
        XCTAssertEqual(busy.most, 1)
        XCTAssertFalse(busy.wasOnMain)
        XCTAssertEqual(app.settings.language, .russian, "the other settings stay")
        try await closeInTime(app)
    }

    func testABuildThatCannotReceiveSaysSoAndDoesNothing() async throws {
        for (platform, name) in [(nil, "app"), (push, nil)] as [(FakePush?, String?)] {
            let app = try await launched(push: platform, name: name)
            try await waitUntil("read") { app.push.isOn == true }
            XCTAssertFalse(app.push.isInBuild)
            app.push.set(on: false)
            app.scene(.background)
            app.scene(.active)
            try await quietWindow(0.05)
            XCTAssertEqual(app.push.isOn, true)
            XCTAssertNil(app.push.blocked)
            try await closeInTime(app)
        }
        XCTAssertEqual(core.savedNotifications, [])
        XCTAssertEqual(push.looks + push.asked + push.registered + push.unregistered, 0)
    }

    /// The person goes to the system's settings and comes back.
    func testThePermissionIsReadAgainOnReturn() async throws {
        push.permitted = .denied
        let app = try await launched(push: push)
        try await waitUntil("cleared") { push.unregistered == 1 && app.push.permission == .denied }
        XCTAssertEqual(app.push.blocked, L10n.mobile_push_blocked)
        push.permitted = .granted
        app.scene(.background)
        app.scene(.active)
        try await waitUntil("asked for") { push.registered == 1 && app.push.blocked == nil }
        push.fail()
        try await waitUntil("told") { app.push.hasFailed }
        XCTAssertEqual(app.push.lines(of: app.accounts[0]), [L10n.mobile_push_no_address])
        XCTAssertEqual(app.pushAccounts.map(\.id), ["a"])
        try await closeInTime(app)
        XCTAssertEqual(Mirror(reflecting: app.push).children.count, 0)
    }

    /// Up to iOS 26 the scene is only inactive under Notification Center, where the notifications can be forbidden.
    func testAPermissionTakenAwayWithoutAMoveIsSeen() async throws {
        push.answer = .token(FakePush.bytes())
        let app = try await launched(push: push)
        try await waitUntil("given") { core.pushTokens.count == 1 }
        let registered = push.registered
        let looks = push.looks
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("a look") { push.looks > looks }
        try await quietWindow(0.05)
        XCTAssertEqual([push.registered, push.unregistered], [registered, 0], "nothing has changed")
        push.permitted = .denied
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("cleared") { push.unregistered == 1 && core.pushClears == 1 }
        XCTAssertEqual(app.push.blocked, L10n.mobile_push_blocked)
        push.permitted = .granted
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("given again") { core.pushTokens.count == 2 && app.push.blocked == nil }
        try await closeInTime(app)
    }

    /// Without an address one more account is a reason to ask for one, an account that only changes is not.
    func testAfterAFailureAnotherSignInAsksAgain() async throws {
        let core = FakeCore([
            FakeAccount("a", state: Records.state(phase: .signedIn)), FakeAccount("b", state: Records.state()),
        ])
        let app = AppModel(core: core, push: push, pushName: "app.sandbox", log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("asked for") { push.registered > 0 && app.lifecycle.state == .started }
        push.fail()
        try await waitUntil("told") { app.push.hasFailed }
        try await quietWindow(0.05)
        let before = push.registered
        let (first, second) = (try XCTUnwrap(core.fake("a")), try XCTUnwrap(core.fake("b")))
        first.move(to: .suspended)
        try first.publish()
        try await waitUntil("the state") { app.account("a")?.state.phase == .suspended }
        try await quietWindow(0.05)
        XCTAssertEqual(push.registered, before)
        second.move(to: .signedIn)
        try second.publish()
        try await waitUntil("asked for again") { push.registered == before + 1 }
        XCTAssertTrue(app.push.hasFailed, "no address has come yet")
        try await closeInTime(app)
    }

    /// An older look that ends after a newer one says nothing.
    func testAnOldAnswerOfTheSystemDoesNotCount() async throws {
        let app = try await launched(push: push)
        try await waitUntil("given") { push.registered == 1 && app.push.permission == .granted }
        let gate = Gate()
        push.holdLooks(at: gate)
        let looks = push.looks
        app.push.check()
        try await waitUntil("the old look") { push.looks == looks + 1 }
        push.holdLooks(at: nil)
        push.permitted = .denied
        app.push.check()
        try await waitUntil("the new one") { app.push.permission == .denied }
        push.permitted = .granted
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(app.push.permission, .denied)
        try await closeInTime(app)
    }

    func testTheCoreHasTheSwitchBeforeThePhoneIsUnregistered() async throws {
        let app = try await launched(push: push)
        try await waitUntil("asked for") { push.registered == 1 }
        let busy = Busy()
        core.onSettings { busy.enter() }
        app.push.set(on: false)
        try await waitUntil("the write") { busy.entered == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(push.unregistered, 0, "unregistered before the core had it")
        busy.open()
        try await waitUntil("cleared") { push.unregistered == 1 && core.pushClears == 1 }
        try await closeInTime(app)
    }

    func testTheRemovalOfTheLastWorkspaceUnregistersThePhone() async throws {
        push.answer = .token(FakePush.bytes())
        let app = try await launched(push: push)
        try await waitUntil("given") { core.pushTokens.count == 1 }
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("cleared") { app.accounts.isEmpty && push.unregistered == 1 && core.pushClears == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual([push.unregistered, core.pushClears], [1, 1])
        try await closeInTime(app)
    }

    /// The core ends with `close()`, whatever the system is still asked.
    func testALookUnderWayDoesNotHoldTheCore() async throws {
        var core: FakeCore? = FakeCore([FakeAccount("a", state: Records.state(phase: .signedIn))])
        let held = FakeLife.Weak(object: core)
        let gate = Gate()
        push.holdLooks(at: gate)
        let app = AppModel(core: try XCTUnwrap(core), push: push, pushName: "app.sandbox", log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("the look") { app.push.isOn != nil && push.looks >= 2 }
        core = nil
        try await closeInTime(app)
        try await waitUntil("the core's end") { held.object == nil }
        gate.open()
    }

    /// Only a change of what the phases say is an event.
    func testAStateThatChangesNothingAsksForNothing() async throws {
        let account = try XCTUnwrap(core.fake("a"))
        let app = try await launched(push: push)
        try await waitUntil("asked for") { push.registered == 1 }
        // Until a token is there each event would ask for one again.
        for phase in [AccountPhase.suspended, .signedIn] {
            account.move(to: phase)
            try account.publish()
            try await waitUntil("the state") { app.accounts[0].state.phase == phase }
        }
        try await quietWindow(0.05)
        XCTAssertEqual(push.registered, 1)
        account.move(to: .signedOut(reason: nil))
        try account.publish()
        try await waitUntil("cleared") { push.unregistered == 1 && core.pushClears == 1 }
        XCTAssertEqual(app.pushAccounts.count, 0)
        account.move(to: .signedIn)
        try account.publish()
        try await waitUntil("asked for again") { push.registered == 2 }
        try await closeInTime(app)
    }
}
