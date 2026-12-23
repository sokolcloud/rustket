import RustketCore
import XCTest

@testable import RustketKit

/// The sign-in of an account whose model shows the states, as in the app.
@MainActor
final class LoginModelTests: XCTestCase {
    private let account = FakeAccount()
    private let log = FakeLog()
    private var told: [LocalizedText] = []
    private var model: AccountModel!
    private var login: LoginModel { model.login }

    private nonisolated static let refused = FfiError.Unauthorized(rejection: .invalidCredentials)

    override func setUp() async throws {
        let log = log
        model = AccountModel(
            calls: account, tracker: CallTracker(), browser: .none, onShow: {}, onSignedIn: {}, onNotice: { _ in },
            onLink: { _, _ in }, tell: { self.told.append($0) }, log: { log.write($0) })
    }

    override func tearDown() async throws {
        model.close()
        model = nil
    }

    /// The account shows this prompt, or the form.
    private func show(_ prompt: TwoFactorPrompt?, busy: Bool = false) async throws {
        let revision = account.state().revision + 1
        account.set(Records.state(revision, login: Records.login(busy: busy, prompt: prompt)))
        try account.publish()
        try await waitUntil("the state") { model.state.revision == revision }
    }

    private func count(_ call: String) -> Int { account.calls.filter { $0 == call }.count }

    // The sign-in

    func testTheStateShowsTheSignInWhenItReturns() async throws {
        // The fake tells its observer nothing by itself.
        await login.signIn(user: "alice", password: "secret-pw")
        XCTAssertEqual(model.state.phase, .signedIn)
        XCTAssertEqual(login.inFlight, 0)
        XCTAssertNil(login.error)
        XCTAssertEqual(login.tries, 0)
    }

    func testTheNameIsTrimmedAndThePasswordIsNot() async throws {
        account.onLogin { _, password in
            XCTAssertTrue(password == " pw ", "the password was changed")
            return .signedIn
        }
        await login.signIn(user: " alice\n", password: " pw ")
        XCTAssertTrue(account.signIns == ["alice"], "another name, or more than one")
        // Nothing to send.
        await login.signIn(user: " ", password: "pw")
        await login.signIn(user: "alice", password: "")
        XCTAssertEqual(account.signIns.count, 1)
    }

    func testAFailedSignInAlsoReadsTheState() async throws {
        let account = account
        account.onLogin { _, _ in
            account.move(to: .signedOut(reason: .rejected))
            throw Self.refused
        }
        await login.signIn(user: "alice", password: "wrong")
        XCTAssertEqual(model.state.phase, .signedOut(reason: .rejected))
    }

    func testEachFailureIsToldAndCounted() async throws {
        let errors: [(any Error, LocalizedText?, tries: Int)] = [
            (Self.refused, Sentences.text(Self.refused), 1),
            // The same sentence is another event.
            (Self.refused, Sentences.text(Self.refused), 2),
            (FfiError.Cancelled, nil, 2),
            (NoFfiError(), LocalizedText(key: "app.error", args: []), 3),
        ]
        for (error, sentence, tries) in errors {
            account.onLogin { _, _ in throw error }
            await login.signIn(user: "alice", password: "secret-pw")
            XCTAssertEqual(login.error, sentence, ErrorName.of(error))
            XCTAssertEqual(login.tries, tries, ErrorName.of(error))
            XCTAssertEqual(login.inFlight, 0)
        }
        // A new sign-in clears the error at once.
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            return .signedIn
        }
        let next = Task { await login.signIn(user: "alice", password: "secret-pw") }
        try await waitUntil("the next sign-in") { account.signIns.count == 5 }
        XCTAssertNil(login.error)
        XCTAssertEqual(login.inFlight, 1)
        gate.open()
        try await FakeLife.returns("the next sign-in") { await next.value }
        XCTAssertEqual(login.inFlight, 0)
    }

    func testNoSecondCallWhileOneIsUnderWay() async throws {
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            throw Self.refused
        }
        let run = Task { await login.signIn(user: "alice", password: "pw") }
        try await waitUntil("the sign-in") { account.signIns.count == 1 }
        try await FakeLife.returns("the others") { [login] in
            await login.signIn(user: "bob", password: "pw")
            await login.submitCode("123456")
            await login.reloadOptions()
        }
        XCTAssertEqual(account.calls, ["setObserver", "login"])
        gate.open()
        try await FakeLife.returns("the sign-in") { await run.value }
        XCTAssertNotNil(login.error)
        // Nor while the core is at work without a call of ours.
        try await show(nil, busy: true)
        await login.signIn(user: "bob", password: "pw")
        XCTAssertTrue(account.signIns == ["alice"], "another name, or more than one")
    }

    func testTheErrorGoesOnceTheAccountIsSignedIn() async throws {
        let account = account
        account.onLogin { _, _ in throw Self.refused }
        await login.signIn(user: "alice", password: "wrong")
        // Another state keeps it.
        try await show(nil)
        XCTAssertNotNil(login.error)
        for phase in [AccountPhase.signedIn, .suspended] {
            account.move(to: .signedOut(reason: nil))
            await login.signIn(user: "alice", password: "wrong")
            XCTAssertNotNil(login.error)
            account.move(to: phase)
            try account.publish()
            try await waitUntil("signed in") { model.state.phase == phase }
            XCTAssertNil(login.error)
        }
    }

    /// The core's own way in, such as a token that could be read at last.
    func testAFailureOfAnAccountThatIsSignedInIsNotTold() async throws {
        let account = account
        account.onLogin { _, _ in
            account.move(to: .signedIn)
            throw Self.refused
        }
        await login.signIn(user: "alice", password: "pw")
        XCTAssertEqual(model.state.phase, .signedIn)
        XCTAssertNil(login.error)
        XCTAssertEqual(login.tries, 0)
    }

    // The end of a round

    func testAFailureThatComesAfterCancelIsNotTold() async throws {
        let gate = Gate()
        account.onLogin { _, _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        let run = Task { await login.signIn(user: "alice", password: "pw") }
        try await waitUntil("the sign-in") { account.signIns.count == 1 }
        login.cancel()
        XCTAssertEqual(account.calls.last, "cancel")
        // It still counts: a second one now could end in either order.
        XCTAssertEqual(login.inFlight, 1)
        gate.open()
        try await FakeLife.returns("the sign-in") { await run.value }
        XCTAssertNil(login.error)
        XCTAssertEqual(login.tries, 0)
        XCTAssertEqual(login.inFlight, 0)
        // The next one's failure is.
        await login.signIn(user: "alice", password: "pw")
        XCTAssertEqual(login.tries, 1)
    }

    func testCancelTakesTheErrorAlong() async throws {
        try await show(Records.prompt())
        account.onCode { _ in throw FfiError.TwoFactorInvalid }
        await login.submitCode("000000")
        XCTAssertEqual(login.error?.key, "errors.two_factor_invalid")
        login.cancel()
        XCTAssertNil(login.error)
        XCTAssertNil(model.state.login?.twoFactor)
    }

    func testACodeWithoutARoundIsNotTold() async throws {
        account.onCode { _ in throw FfiError.NoLoginInProgress }
        await login.submitCode("123456")
        account.onMail { throw FfiError.NoLoginInProgress }
        await login.resendCode()
        XCTAssertNil(login.error)
        XCTAssertEqual(login.tries, 0)
        XCTAssertEqual(told, [])
        XCTAssertEqual(log.lines, ["code not accepted: noLoginInProgress", "no new code: noLoginInProgress"])
    }

    // The code

    func testACodeIsTrimmedAndAPasswordIsNot() async throws {
        let sent = FakeLog()
        account.onCode {
            sent.write($0)
            return .signedIn
        }
        for method in [TwoFactorMethod.email, .totp, .password] {
            try await show(Records.prompt(method))
            await login.submitCode(" 12 ")
        }
        XCTAssertTrue(sent.lines == ["12", "12", " 12 "], "trimmed otherwise")
        try await show(Records.prompt())
        await login.submitCode(" \n")
        XCTAssertEqual(sent.lines.count, 3)
    }

    func testARoundIsAPromptThatAppearsOrChangesItsMethod() async throws {
        XCTAssertEqual(login.round, 0)
        try await show(Records.prompt(.totp))
        XCTAssertEqual(login.round, 1)
        // The same prompt with news of its mail.
        try await show(Records.prompt(.email))
        XCTAssertEqual(login.round, 2)
        try await show(Records.prompt(.email, sent: false, expires: 1))
        XCTAssertEqual(login.round, 2)
        try await show(nil)
        XCTAssertEqual(login.round, 2)
        try await show(Records.prompt(.email))
        XCTAssertEqual(login.round, 3)
        // A call alone is no round.
        account.onCode { _ in throw FfiError.TwoFactorInvalid }
        await login.submitCode("000000")
        XCTAssertEqual(login.round, 3)
    }

    func testAfterTooManyWrongCodesTheMailsCodeIsSpent() async throws {
        let tooMany = FfiError.Unauthorized(rejection: .twoFactorAttemptsExceeded)
        func submit(_ failure: FfiError) async {
            account.onCode { _ in throw failure }
            await login.submitCode("000000")
        }
        try await show(Records.prompt())
        await submit(.TwoFactorInvalid)
        XCTAssertFalse(login.codeIsSpent)
        await submit(tooMany)
        XCTAssertTrue(login.codeIsSpent)
        // Also while the next one is checked, and when that fails for another reason.
        let gate = Gate()
        account.onCode { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        let next = Task { await login.submitCode("000000") }
        try await waitUntil("the code") { login.inFlight == 1 }
        XCTAssertNil(login.error)
        XCTAssertTrue(login.codeIsSpent)
        gate.open()
        try await FakeLife.returns("the code") { await next.value }
        XCTAssertTrue(login.codeIsSpent)
        // The server mailed a new one with this refusal.
        await submit(.TwoFactorInvalid)
        XCTAssertFalse(login.codeIsSpent)

        await submit(tooMany)
        account.onMail { throw FfiError.Timeout }
        await login.resendCode()
        XCTAssertTrue(login.codeIsSpent)
        account.onMail {}
        await login.resendCode()
        XCTAssertFalse(login.codeIsSpent)

        await submit(tooMany)
        login.cancel()
        XCTAssertFalse(login.codeIsSpent)
    }

    /// Also one that ended without the person.
    func testNothingToldOfARoundIsLeftForTheNext() async throws {
        account.onCode { _ in throw FfiError.Unauthorized(rejection: .twoFactorAttemptsExceeded) }
        try await show(Records.prompt())
        await login.submitCode("000000")
        XCTAssertTrue(login.codeIsSpent)
        XCTAssertNotNil(login.error)
        try await show(nil)
        XCTAssertFalse(login.codeIsSpent)
        XCTAssertNil(login.error)
        // A right code, and the server asks for one more.
        try await show(Records.prompt())
        let round = login.round
        await login.submitCode("000000")
        XCTAssertTrue(login.codeIsSpent)
        account.onCode { _ in .twoFactorRequired(prompt: Records.prompt()) }
        await login.submitCode("123456")
        XCTAssertFalse(login.codeIsSpent)
        XCTAssertEqual(login.round, round + 1)
    }

    // The new mail

    func testANewMailIsToldAndLocksNothing() async throws {
        try await show(Records.prompt())
        let gate = Gate()
        account.onMail { await gate.pass() }
        account.onCode { _ in throw FfiError.TwoFactorInvalid }
        let mail = Task { await login.resendCode() }
        try await waitUntil("the mail") { count("mail") == 1 }
        XCTAssertTrue(login.resending)
        XCTAssertEqual(login.inFlight, 0)
        // One mail at a time, a code meanwhile.
        try await FakeLife.returns("the second") { [login] in await login.resendCode() }
        await login.submitCode("000000")
        XCTAssertEqual(count("mail"), 1)
        XCTAssertEqual(login.tries, 1)
        XCTAssertEqual(told, [])
        gate.open()
        try await FakeLife.returns("the mail") { await mail.value }
        XCTAssertFalse(login.resending)
        XCTAssertEqual(told, [L10n.login_tfa_resent])
        // The code's failure is not the mail's to clear.
        XCTAssertEqual(login.error?.key, "errors.two_factor_invalid")
    }

    func testAMailThatFailsIsTold() async throws {
        try await show(Records.prompt())
        account.onMail { throw FfiError.RateLimited(retryAfterMs: 5000) }
        await login.resendCode()
        XCTAssertEqual(login.error?.key, Sentences.text(FfiError.RateLimited(retryAfterMs: 5000)).key)
        XCTAssertEqual(login.tries, 1)
        XCTAssertFalse(login.resending)
        XCTAssertEqual(told, [])
        // The next one clears it at once.
        account.onMail {}
        await login.resendCode()
        XCTAssertNil(login.error)
    }

    func testAMailOfACancelledRoundTellsNothingAndHoldsUpNoOther() async throws {
        for failure in [nil, FfiError.Timeout] {
            try await show(Records.prompt())
            let (old, new) = (Gate(), Gate())
            account.onMail {
                await old.pass()
                if let failure { throw failure }
            }
            let mails = count("mail")
            let first = Task { await login.resendCode() }
            try await waitUntil("the mail") { count("mail") == mails + 1 }
            login.cancel()
            XCTAssertFalse(login.resending)
            try await show(Records.prompt())
            account.onMail {
                await new.pass()
                throw FfiError.Cancelled
            }
            let second = Task { await login.resendCode() }
            try await waitUntil("the next round's mail") { count("mail") == mails + 2 }
            old.open()
            try await FakeLife.returns("the mail") { await first.value }
            XCTAssertTrue(login.resending)
            XCTAssertNil(login.error)
            XCTAssertEqual(told, [])
            new.open()
            try await FakeLife.returns("the next round's mail") { await second.value }
            XCTAssertFalse(login.resending)
        }
    }

    /// The last wrong code is refused while the new mail is on its way.
    func testANewMailEndsWhatWasSaidOfTheSpentCode() async throws {
        try await show(Records.prompt())
        let gate = Gate()
        account.onMail { await gate.pass() }
        account.onCode { _ in throw FfiError.Unauthorized(rejection: .twoFactorAttemptsExceeded) }
        let mail = Task { await login.resendCode() }
        try await waitUntil("the mail") { count("mail") == 1 }
        await login.submitCode("000000")
        XCTAssertTrue(login.codeIsSpent)
        XCTAssertNotNil(login.error)
        gate.open()
        try await FakeLife.returns("the mail") { await mail.value }
        XCTAssertFalse(login.codeIsSpent)
        XCTAssertNil(login.error)
        XCTAssertEqual(told, [L10n.login_tfa_resent])
    }

    /// The code was accepted while a new mail was asked for.
    func testAMailThatEndsAfterTheSignInTellsNothing() async throws {
        try await show(Records.prompt())
        let gate = Gate()
        account.onMail {
            await gate.pass()
            throw FfiError.Timeout
        }
        let mail = Task { await login.resendCode() }
        try await waitUntil("the mail") { count("mail") == 1 }
        await login.submitCode("123456")
        XCTAssertEqual(model.state.phase, .signedIn)
        gate.open()
        try await FakeLife.returns("the mail") { await mail.value }
        XCTAssertNil(login.error)
        XCTAssertEqual(told, [])
        XCTAssertFalse(login.resending)
    }

    // The options

    func testReloadingTheOptions() async throws {
        let account = account
        let gate = Gate()
        account.onReload {
            await gate.pass()
            let error = ErrorInfo(kind: .timeout, reason: nil)
            account.set(Records.state(2, login: Records.login(options: nil, error: error)))
            throw FfiError.Timeout
        }
        account.onLogin { _, _ in throw Self.refused }
        await login.signIn(user: "alice", password: "wrong")
        let run = Task { await login.reloadOptions() }
        try await waitUntil("the reload") { count("reload") == 1 }
        XCTAssertTrue(login.reloading)
        XCTAssertEqual(login.inFlight, 1)
        XCTAssertNil(login.error)
        try await FakeLife.returns("the second") { [login] in await login.reloadOptions() }
        gate.open()
        try await FakeLife.returns("the reload") { await run.value }
        // The state tells its failure, nothing beside it.
        XCTAssertNotNil(model.state.login?.optionsError)
        XCTAssertNil(login.error)
        XCTAssertEqual(login.tries, 1)
        XCTAssertEqual(login.optionsTries, 1)
        XCTAssertFalse(login.reloading)
        XCTAssertEqual(login.inFlight, 0)
        account.onReload {
            account.set(Records.state(3))
            return Records.options
        }
        await login.reloadOptions()
        XCTAssertNotNil(model.state.login?.options)
        XCTAssertEqual(login.optionsTries, 2)
        XCTAssertEqual(count("reload"), 2)
        XCTAssertEqual(log.lines, ["sign-in failed: unauthorized", "login options not loaded: timeout"])
    }
}
