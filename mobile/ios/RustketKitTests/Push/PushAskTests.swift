import RustketCore
import XCTest

@testable import RustketKit

/// When the system's question comes, and what follows it.
@MainActor
final class PushAskTests: XCTestCase {
    private let account = FakeAccount("a", state: Records.state(phase: .signedIn))
    private let push = FakePush(.never)
    private let window = FakeWindow()
    private var core: FakeCore!
    private var app: AppModel!

    override func tearDown() async throws {
        if let app { try await closeInTime(app) }
        app = nil
    }

    private func launch(active: Bool = true, pending: Bool = false) async throws {
        core = core ?? FakeCore([account], pending: pending)
        app = AppModel(core: core, window: window, push: push, pushName: "app.sandbox", log: { _ in })
        // The first look is over before the start: one that came later would ask for a token once more.
        let gate = Gate()
        core.life.hold(.start, at: gate)
        app.launch()
        if active {
            app.scene(.active)
            try await waitUntil("the first look") { app.push.permission != nil }
        }
        gate.open()
        try await waitUntil("started") { app.lifecycle.state == .started }
        try await waitUntil("read") { app.push.isOn != nil && app.push.permission != nil }
    }

    private func move(to phase: AccountPhase, _ account: FakeAccount? = nil) async throws {
        let account = account ?? self.account
        account.move(to: phase)
        try account.publish()
        try await waitUntil("the state") { app.account(account.id)?.state.phase == phase }
    }

    private func notAsked(line: UInt = #line) async throws {
        try await quietWindow(0.05)
        XCTAssertEqual(push.asked, 0, line: line)
    }

    private func asked(_ times: Int = 1, line: UInt = #line) async throws {
        try await waitUntil("the question") { push.asked >= times }
        try await quietWindow(0.05)
        XCTAssertEqual(push.asked, times, line: line)
    }

    func testAnAnswerToThePermissionAsksForTheToken() async throws {
        account.set(Records.state())
        try await launch()
        try await notAsked()
        let gate = Gate()
        push.holdQuestion(at: gate)
        try await move(to: .signedIn)
        try await asked()
        XCTAssertEqual(push.registered, 0)
        // No scene event in between.
        gate.open()
        try await waitUntil("asked for") { push.registered == 1 }
        XCTAssertEqual(app.push.permission, .granted)
    }

    func testANoIsReadToo() async throws {
        push.says = false
        try await launch()
        try await waitUntil("blocked") { app.push.blocked == L10n.mobile_push_blocked }
        try await asked()
        XCTAssertEqual(push.registered, 0)
    }

    func testTheQuestionComesOnce() async throws {
        // The system says still that nobody was asked.
        push.says = nil
        try await launch()
        try await asked()
        app.scene(.inactive)
        app.scene(.active)
        app.scene(.background)
        app.scene(.active)
        try await move(to: .signedOut(reason: nil))
        try await move(to: .signedIn)
        try await asked()
        // The app ended under it: the next one asks.
        try await closeInTime(app)
        try await launch()
        try await asked(2)
    }

    func testNotTwoQuestionsAtATime() async throws {
        let gate = Gate()
        push.holdQuestion(at: gate)
        try await launch()
        try await asked()
        app.push.set(on: false)
        app.push.set(on: true)
        try await asked()
        gate.open()
        try await waitUntil("asked for") { push.registered > 0 }
        try await asked()
    }

    func testNotOverTheTerms() async throws {
        core = FakeCore([account], pending: true)
        // Answered at once, the start could find the permission given and ask for a token of its own.
        let gate = Gate()
        push.holdQuestion(at: gate)
        try await launch()
        XCTAssertEqual(app.screen, .terms)
        try await notAsked()
        XCTAssertEqual(push.registered + push.unregistered, 0, "the tokens have started")
        app.terms.accept()
        try await asked()
        XCTAssertEqual(push.registered, 0)
        gate.open()
        try await waitUntil("asked for") { push.registered == 1 }
    }

    func testNotOverTheBrowser() async throws {
        account.set(Records.state())
        window.goesOnClose = false
        try await launch()
        let login = app.accounts[0].login
        let run = Task { await login.begin(Records.service("cas", .cas)) }
        try await waitUntil("the window") { app.browser.isUp }
        // Signed in under the window, which leaves the screen a moment later.
        try await move(to: .signedIn)
        XCTAssertEqual(app.screen, .home(id: "a"))
        try await notAsked()
        window.leave()
        try await asked()
        await run.value
    }

    func testNotOverTheQuestionWhetherToLeave() async throws {
        account.onPending { true }
        push.permitted = .granted
        try await launch()
        app.leave.ask(.signOut, serverId: "a")
        try await waitUntil("the warning") { app.leave.ask?.step == .warning }
        push.permitted = .never
        app.push.check()
        try await waitUntil("read") { app.push.permission == .never }
        try await notAsked()
        app.leave.cancel()
        try await asked()
    }

    func testNotOverAWarning() async throws {
        push.permitted = .granted
        try await launch()
        core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com") }
        app.handleLink("x")
        try await waitUntil("the warning") { app.warning != nil }
        push.permitted = .never
        app.push.check()
        try await waitUntil("read") { app.push.permission == .never }
        try await notAsked()
        app.dismissWarning()
        try await asked()
    }

    func testNotUnderASheetOfTheSystem() async throws {
        push.permitted = .granted
        try await launch()
        app.scene(.inactive)
        push.permitted = .never
        app.push.check()
        try await waitUntil("read") { app.push.permission == .never }
        try await notAsked()
        app.scene(.active)
        try await asked()
    }

    /// What holds it back came in the same moment as what made it due.
    func testNotWhenItsMomentIsOverAlready() async throws {
        core = FakeCore([account])
        core.setNotifications(false)
        try await launch()
        app.push.set(on: true)
        app.scene(.inactive)
        try await notAsked()
        app.scene(.active)
        try await asked()
        // The other way round: the switch is off again before it stands.
        app.push.set(on: false)
        push.permitted = .never
        app.push.check()
        try await waitUntil("read") { app.push.permission == .never }
        app.push.set(on: true)
        app.push.set(on: false)
        try await asked()
    }

    func testNotOverAddAWorkspaceNorTheTextOfAMessage() async throws {
        push.permitted = .granted
        account.set(Records.list(2, loaded: true, Records.section("all", Records.row("r"))))
        let message = Records.message("m1", at: 1000, body: RowRecords.plain("words"))
        account.opens(with: Records.timeline([message], rid: "r"))
        try await launch()
        try await waitUntil("the rooms") { app.accounts[0].rooms.latest.loaded }
        app.open(.room(rid: "r"))
        try await waitUntil("the room") { app.room("r")?.phase == .open }
        app.room("r")?.draw(in: Records.setting())
        try await waitUntil("drawn") { app.room("r")?.view.lines.contains { $0.id == "m:m1" } ?? false }
        app.room("r")?.selectText("m1")
        XCTAssertTrue(app.isSelectingText)
        push.permitted = .never
        app.push.check()
        try await waitUntil("read") { app.push.permission == .never }
        try await notAsked()
        app.room("r")?.endSelecting()
        app.openAddServer()
        try await notAsked()
        app.back()
        try await asked()
    }

    func testNotWithTheSwitchOffAndAgainWhenItIsTurnedOn() async throws {
        core = FakeCore([account])
        core.setNotifications(false)
        try await launch()
        try await notAsked()
        push.says = nil
        app.push.set(on: true)
        try await asked()
        app.push.set(on: false)
        try await asked()
        app.push.set(on: true)
        try await asked(2)
    }

    func testNotForARestoredAccountThatIsNotThereYet() async throws {
        account.set(Records.state(phase: .restoring))
        try await launch()
        try await notAsked()
        try await move(to: .signedIn)
        try await asked()
    }

    func testAQuestionThatIsStillOpenAtTheEndLeadsToNothing() async throws {
        let gate = Gate()
        push.holdQuestion(at: gate)
        try await launch()
        try await asked()
        let looks = push.looks
        try await closeInTime(app)
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(push.looks, looks)
        XCTAssertEqual(push.registered, 0)
        XCTAssertEqual(app.push.permission, .never)
    }
}
