import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The sign-ins that ask for a second factor, each to its end.
@MainActor
final class TwoFactorFlowTests: FlowTestCase {
    private static let refused = "code not accepted: twoFactorInvalid"

    private var account: AccountModel!
    private var login: LoginModel { account.login }
    private var prompt: TwoFactorPrompt? { account.state.login?.twoFactor }

    override func tearDown() async throws {
        account = nil
        try await super.tearDown()
    }

    /// The password is accepted, the server asks for the method.
    @discardableResult
    private func asked(_ scene: String, _ method: TwoFactorMethod) async throws -> MockServer {
        let mock = try await MockServer.start(scene: scene)
        try await phone.start()
        try await phone.acceptTerms()
        account = try await phone.add(mock.url)
        try await password()
        XCTAssertEqual(prompt?.method, method)
        XCTAssertEqual(login.round, 1)
        return mock
    }

    private func password() async throws {
        await login.signIn(user: "maya", password: "maya-pass")
        XCTAssertNil(login.error?.key)
        XCTAssertEqual(account.state.login.map { LoginRules.panel($0, account.login) }, .code)
        XCTAssertEqual(phone.app.screen, .login(id: account.id))
    }

    /// The code is refused with this sentence, and the prompt stays.
    private func refused(_ code: String, _ key: String = "errors.two_factor_invalid", line: UInt = #line) async {
        let tries = login.tries
        await login.submitCode(code)
        XCTAssertEqual(login.error?.key, key, line: line)
        XCTAssertEqual(login.tries, tries + 1, line: line)
        XCTAssertNotNil(prompt, line: line)
    }

    private func signsIn(_ code: String, line: UInt = #line) async {
        await login.submitCode(code)
        XCTAssertNil(login.error?.key, line: line)
        XCTAssertEqual(account.state.phase, .signedIn, line: line)
        XCTAssertEqual(phone.app.screen, .home(id: account.id), line: line)
    }

    private func lines(_ prompt: TwoFactorPrompt) -> CodeLines {
        LoginText.codeLines(prompt, spent: login.codeIsSpent, now: Date()) { _ in "" }
    }

    private func newMail() async throws {
        await login.resendCode()
        XCTAssertNil(login.error?.key)
        XCTAssertEqual(phone.app.messages.current?.text, L10n.login_tfa_resent)
        phone.closeMessages()
        XCTAssertEqual(prompt?.codeSent, true)
    }

    func testACodeOfTheApp() async throws {
        try await asked("two-factor-app", .totp)
        await refused("000000")
        await signsIn(" 123456 ")
        phone.expectedLog = [Self.refused]
    }

    func testABackupCode() async throws {
        try await asked("two-factor-app", .totp)
        await signsIn("ABCD-1234")
    }

    func testAMailedCodeThatIsWrongTooOften() async throws {
        try await asked("two-factor-mail", .email)
        XCTAssertEqual(prompt?.codeSent, true)
        XCTAssertNil(prompt?.expiresAtMs)
        for _ in 1...4 {
            await refused("000000")
            // The first refusal brings the expiry.
            let prompt = try XCTUnwrap(prompt)
            XCTAssertNotNil(lines(prompt).help)
            XCTAssertNotNil(lines(prompt).expiry)
            XCTAssertFalse(LoginText.hasExpired(prompt, now: Date()))
        }
        await refused("000000", "mobile.error.two_factor_attempts")
        XCTAssertNotNil(lines(try XCTUnwrap(prompt)).help)
        XCTAssertNil(lines(try XCTUnwrap(prompt)).expiry)
        try await newMail()
        await signsIn("123456")
        XCTAssertEqual(login.round, 1)
        phone.expectedLog = Array(repeating: Self.refused, count: 4) + ["code not accepted: unauthorized"]
    }

    /// Without asking for one: the server mails it with the next refusal.
    func testAfterTooManyTheNextCodeBringsANewMail() async throws {
        try await asked("two-factor-mail", .email)
        for _ in 1...4 {
            await refused("000000")
        }
        await refused("000000", "mobile.error.two_factor_attempts")
        await refused("123456")
        XCTAssertEqual(prompt?.codeSent, true)
        await signsIn("123456")
        phone.expectedLog =
            Array(repeating: Self.refused, count: 4) + ["code not accepted: unauthorized", Self.refused]
    }

    func testTheCodeOfAnEarlierMail() async throws {
        try await asked("two-factor-mail-old", .email)
        let prompt = try XCTUnwrap(prompt)
        XCTAssertEqual(lines(prompt).help, L10n.mobile_login_tfa_email_not_sent)
        XCTAssertFalse(LoginText.hasExpired(prompt, now: Date()))
        XCTAssertNotNil(prompt.expiresAtMs)
        await signsIn("123456")
    }

    /// Nobody is sent to the earlier mail any more.
    func testTheCodeOfAnEarlierMailThatIsWrongTooOften() async throws {
        try await asked("two-factor-mail-old", .email)
        for _ in 1...4 {
            await refused("000000")
            XCTAssertEqual(lines(try XCTUnwrap(prompt)).help, L10n.mobile_login_tfa_email_not_sent)
        }
        await refused("000000", "mobile.error.two_factor_attempts")
        XCTAssertEqual(lines(try XCTUnwrap(prompt)), CodeLines(help: nil, expiry: nil))
        try await newMail()
        XCTAssertNotNil(lines(try XCTUnwrap(prompt)).help)
        await signsIn("123456")
        phone.expectedLog = Array(repeating: Self.refused, count: 4) + ["code not accepted: unauthorized"]
    }

    func testAnExpiredCodeNeedsANewMail() async throws {
        try await asked("two-factor-mail-expired", .email)
        XCTAssertEqual(lines(try XCTUnwrap(prompt)), CodeLines(help: nil, expiry: L10n.mobile_login_tfa_expired))
        await refused("123456")
        try await newMail()
        XCTAssertFalse(LoginText.hasExpired(try XCTUnwrap(prompt), now: Date()))
        await signsIn("123456")
        phone.expectedLog = [Self.refused]
    }

    func testThePasswordOnceMore() async throws {
        try await asked("two-factor-password", .password)
        await refused("wrong")
        await signsIn("maya-pass")
        phone.expectedLog = [Self.refused]
    }

    func testAMailThatCannotBeAskedForIsTold() async throws {
        let mock = try await asked("two-factor-mail", .email)
        try await mock.answer(.mail, .cut)
        await login.resendCode()
        XCTAssertEqual(login.error?.key, "errors.network")
        XCTAssertNil(phone.app.messages.current)
        try await mock.answer(.mail, .ok)
        try await newMail()
        phone.expectedLog = ["no new code: network"]
    }

    func testAfterCancelACodeIsNotTold() async throws {
        try await asked("two-factor-app", .totp)
        await refused("000000")
        login.cancel()
        XCTAssertNil(login.error)
        try await waitUntil("the form") { prompt == nil }
        XCTAssertEqual(account.state.login.map { LoginRules.errorAt($0, account.login) }, .form)
        await login.submitCode("123456")
        XCTAssertNil(login.error?.key)
        guard case .NoLoginInProgress? = phone.core.errors.last as? FfiError else {
            return XCTFail("\(phone.core.errors.map(ErrorName.of))")
        }
        // The next round is a new one.
        try await password()
        XCTAssertEqual(login.round, 2)
        await signsIn("123456")
        phone.expectedLog = [Self.refused, "code not accepted: noLoginInProgress"]
    }

    /// The answer to the code is held; "Cancel" does not wait for it.
    func testCancelWhileACodeIsChecked() async throws {
        let mock = try await asked("two-factor-app", .totp)
        try await mock.answer(.code, .hold)
        let login = login
        let code = Task { await login.submitCode("123456") }
        try await waitUntil("busy") { account.state.login?.busy == true }
        XCTAssertEqual(login.inFlight, 1)
        login.cancel()
        try await FakeLife.returns("the code") { await code.value }
        XCTAssertNil(login.error?.key)
        XCTAssertEqual(login.tries, 0)
        XCTAssertEqual(login.inFlight, 0)
        try await waitUntil("the form") { prompt == nil && account.state.login?.busy == false }
        try await mock.answer(.code, .ok)
        XCTAssertEqual(account.state.phase, .signedOut(reason: nil))
        phone.expectedLog = ["code not accepted: cancelled"]
    }
}
