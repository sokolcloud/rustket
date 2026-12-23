import RustketCore
import XCTest

@testable import RustketKit

/// Where VoiceOver goes on the sign-in screen, through the model that brings the changes.
@MainActor
final class SpokenLoginTests: XCTestCase {
    private let account = FakeAccount()
    private let window = FakeWindow()
    private var browser: BrowserDriver!
    private var model: AccountModel!
    private var revision: UInt64 = 1

    override func setUp() async throws {
        browser = BrowserDriver(window: window, mayOpen: { _ in true }, onSettled: {}, log: { _ in })
        browser.scene(active: true)
        model = AccountModel(
            calls: account, tracker: CallTracker(), browser: browser, onShow: {}, onSignedIn: {}, onNotice: { _ in },
            onLink: { _, _ in }, tell: { _ in }, log: { _ in })
    }

    override func tearDown() async throws {
        browser.close()
        model.close()
        model = nil
    }

    private func seen() throws -> LoginSeen { LoginSeen(try XCTUnwrap(model.state.login), model.login) }

    private func show(_ login: LoginScreen) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, login: login))
        try account.publish()
        try await waitUntil("the state") { model.state.revision == next }
    }

    /// What a view does between its drawings before and after `change`.
    private func next(_ change: () async throws -> Void) async throws -> LoginNext? {
        let old = try seen()
        try await change()
        return SpokenRules.next(from: old, to: try seen())
    }

    func testANewPanelLeadsToItsHeading() async throws {
        let code = try await next { try await show(Records.login(prompt: Records.prompt(.totp))) }
        XCTAssertEqual(code, .go(.heading))
        let other = try await next { try await show(Records.login(prompt: Records.prompt(.email))) }
        XCTAssertEqual(other, .go(.heading))
        let mailed = try await next { try await show(Records.login(prompt: Records.prompt(.email, expires: 5))) }
        XCTAssertNil(mailed)
        let form = try await next { try await show(Records.login()) }
        XCTAssertEqual(form, .go(.title))
        // The view saw nothing of the form between two rounds.
        try await show(Records.login(prompt: Records.prompt()))
        let again = try await next {
            try await show(Records.login())
            try await show(Records.login(prompt: Records.prompt()))
        }
        XCTAssertEqual(again, .go(.heading))
        // Nor of the round between two forms.
        try await show(Records.login())
        let nothing = try await next {
            try await show(Records.login(prompt: Records.prompt()))
            try await show(Records.login())
        }
        XCTAssertNil(nothing)
    }

    func testEachConfirmationIsANewPlace() async throws {
        func question(_ id: UInt64, busy: Bool = false) -> LoginScreen {
            Records.login(busy: busy, browser: .deepLink, confirmation: Records.confirmation(id))
        }
        let first = try await next { try await show(question(1)) }
        XCTAssertEqual(first, .go(.heading))
        let same = try await next { try await show(question(1, busy: true)) }
        XCTAssertNil(same)
        let other = try await next { try await show(question(2)) }
        XCTAssertEqual(other, .go(.heading))
        account.onConfirm { _, _ in throw FfiError.Timeout }
        let failed = try await next { await model.login.confirm(2, accept: true) }
        XCTAssertEqual(failed, .go(.error))
    }

    /// Nothing under the window; then the heading of what stands there, or the error.
    func testAfterTheWindow() async throws {
        let account = account
        func begins(_ completion: BrowserCompletion) {
            account.onBegin { _ in
                account.show(Records.login(browser: completion))
                return Records.request()
            }
        }
        begins(.deepLink)
        let opened = try await next { await model.login.begin(nil) }
        XCTAssertNil(opened)
        let ended = try await next { window.end(.closed) }
        XCTAssertNil(ended)
        let form = try await next { window.leave() }
        XCTAssertEqual(form, .go(.title))
        await model.login.begin(nil)
        let failed = try await next { window.finish(.failed) }
        XCTAssertEqual(failed, .go(.error))

        begins(.polling)
        await model.login.begin(nil)
        let panel = try await next { window.finish(.closed) }
        XCTAssertEqual(panel, .go(.heading))
        model.login.openAgain()
        let again = try await next { window.finish(.closed) }
        XCTAssertEqual(again, .go(.heading))
        model.login.openAgain()
        window.goesOnClose = false
        revision = account.state().revision
        let under = try await next {
            try await show(Records.login(browser: .polling, confirmation: Records.confirmation()))
        }
        XCTAssertNil(under)
        let question = try await next { window.leave() }
        XCTAssertEqual(question, .go(.heading))
    }

    /// Back at the form together with a failure.
    func testTheErrorAtTheFormComesBeforeItsTitle() async throws {
        let account = account
        try await show(Records.login(browser: .deepLink, confirmation: Records.confirmation()))
        account.onConfirm { _, _ in
            account.show(Records.login())
            throw FfiError.Timeout
        }
        let failed = try await next { await model.login.confirm(1, accept: true) }
        XCTAssertEqual(failed, .go(.error))
    }

    func testEachRefusalLeadsToItsError() async throws {
        account.onLogin { _, _ in throw FfiError.Unauthorized(rejection: .invalidCredentials) }
        for _ in 1...2 {
            let refused = try await next { await model.login.signIn(user: "alice", password: "wrong") }
            XCTAssertEqual(refused, .go(.error))
        }
        account.onLogin { _, _ in throw FfiError.Cancelled }
        let cancelled = try await next { await model.login.signIn(user: "alice", password: "pw") }
        XCTAssertNil(cancelled)
        account.onLogin { _, _ in throw FfiError.Timeout }
        await model.login.signIn(user: "alice", password: "pw")
        let cleared = try await next { model.login.cancel() }
        XCTAssertNil(cleared)
    }

    func testTheOptionsThatFailAreSaidAndAReloadIsFollowed() async throws {
        let account = account
        let error = ErrorInfo(kind: .timeout, reason: nil)
        let failure = LoginNext.say(L10n.mobile_login_options_failed(error: Sentences.text(error)))
        // The core's own load, said once.
        try await show(Records.login(options: nil))
        let first = try await next { try await show(Records.login(options: nil, error: error)) }
        XCTAssertEqual(first, failure)
        let same = try await next { try await show(Records.login(options: nil, error: error, busy: true)) }
        XCTAssertNil(same)
        try await show(Records.login(options: nil, error: error))
        account.onReload { throw FfiError.Timeout }
        for _ in 1...2 {
            let failed = try await next { await model.login.reloadOptions() }
            XCTAssertEqual(failed, .say(L10n.mobile_login_options_failed(error: Sentences.text(error))))
        }
        account.onReload {
            account.set(Records.state(50))
            return Records.options
        }
        let here = try await next { await model.login.reloadOptions() }
        XCTAssertEqual(here, .go(.title))
        revision = 50
        // By themselves.
        try await show(Records.login(options: nil))
        let loaded = try await next { try await show(Records.login()) }
        XCTAssertNil(loaded)
        // Beside options of before the failure is what there is to say.
        let beside = try await next {
            account.onReload {
                account.set(Records.state(60, login: Records.login(error: error)))
                throw FfiError.Timeout
            }
            await model.login.reloadOptions()
        }
        XCTAssertEqual(beside, failure)
    }

    /// The observer may bring the error before the reload's call has returned.
    func testAReloadsErrorIsSaidWhenItsCallEnds() async throws {
        let account = account
        let gate = Gate()
        account.onReload {
            await gate.pass()
            throw FfiError.Timeout
        }
        let error = ErrorInfo(kind: .timeout, reason: nil)
        let model = try XCTUnwrap(model)
        let run = Task { await model.login.reloadOptions() }
        try await waitUntil("the reload") { model.login.reloading }
        let early = try await next { try await show(Records.login(error: error)) }
        XCTAssertNil(early)
        let end = try await next {
            gate.open()
            try await FakeLife.returns("the reload's end") { await run.value }
        }
        XCTAssertEqual(end, .say(L10n.mobile_login_options_failed(error: Sentences.text(error))))
    }

    /// The form's line is not on screen beside a code.
    func testOptionsThatFailBehindACodeAreNotSaid() async throws {
        let prompt = Records.prompt()
        try await show(Records.login(prompt: prompt))
        let error = ErrorInfo(kind: .timeout, reason: nil)
        let behind = try await next { try await show(Records.login(error: error, prompt: prompt)) }
        XCTAssertNil(behind)
    }
}
