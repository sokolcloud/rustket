import RustketCore
import XCTest

@testable import RustketKit

final class LoginRulesTests: XCTestCase {
    private let methods = [TwoFactorMethod.email, .totp, .password]

    func testThePanelIsTheCodeWhileOneIsAsked() {
        XCTAssertEqual(LoginRules.panel(Records.login(), hidesBrowser: false), .form)
        XCTAssertEqual(LoginRules.panel(Records.login(options: nil), hidesBrowser: false), .form)
        for method in methods {
            XCTAssertEqual(LoginRules.panel(Records.login(prompt: Records.prompt(method)), hidesBrowser: false), .code)
        }
    }

    func testWhatIsAskedComesBeforeThePendingBrowser() {
        let (code, confirmation) = (Records.prompt(), Records.confirmation())
        let expected: [(LoginScreen, hides: Bool, LoginPanel, LoginErrorAt)] = [
            (Records.login(browser: .deepLink), false, .browser, .browser),
            (Records.login(options: nil, browser: .polling), false, .browser, .browser),
            (Records.login(browser: .deepLink), true, .form, .form),
            (Records.login(prompt: code, browser: .deepLink), false, .code, .code),
            (Records.login(prompt: code, browser: .deepLink), true, .code, .code),
            (Records.login(browser: .deepLink, confirmation: confirmation), false, .confirmation, .confirmation),
            (Records.login(browser: .deepLink, confirmation: confirmation), true, .confirmation, .confirmation),
            (Records.login(prompt: code, confirmation: confirmation), false, .confirmation, .confirmation),
        ]
        for (login, hides, panel, at) in expected {
            XCTAssertEqual(LoginRules.panel(login, hidesBrowser: hides), panel)
            XCTAssertEqual(LoginRules.errorAt(login, hidesBrowser: hides), at)
        }
    }

    func testAnErrorStandsAtTheFormItIsAbout() {
        let noForm = LoginOptions(form: false, ldap: false, services: [])
        XCTAssertEqual(LoginRules.errorAt(Records.login(), hidesBrowser: false), .form)
        XCTAssertEqual(LoginRules.errorAt(Records.login(options: nil), hidesBrowser: false), .top)
        XCTAssertEqual(LoginRules.errorAt(Records.login(options: noForm), hidesBrowser: false), .top)
        XCTAssertEqual(LoginRules.errorAt(Records.login(prompt: Records.prompt()), hidesBrowser: false), .code)
        XCTAssertEqual(
            LoginRules.errorAt(Records.login(options: nil, prompt: Records.prompt()), hidesBrowser: false), .code)
    }

    func testAFieldHasTheErrorOnlyWhenItsTextWasRefused() {
        let refused = [LoginErrorAt.form: "errors.unauthorized", .code: "errors.two_factor_invalid"]
        for at in [LoginErrorAt.top, .form, .code, .browser, .confirmation] {
            for key in ["errors.unauthorized", "errors.two_factor_invalid", "errors.network"] {
                let error = LocalizedText(key: key, args: [])
                XCTAssertEqual(LoginRules.refusesField(at, error), refused[at] == key, "\(at) \(key)")
            }
            XCTAssertFalse(LoginRules.refusesField(at, nil))
        }
    }

    /// The keys above are those of the core's sentences.
    func testTheRefusalsOfTheServerAreThese() {
        let password = Sentences.told(FfiError.Unauthorized(rejection: .invalidCredentials))
        XCTAssertTrue(LoginRules.refusesField(.form, password))
        XCTAssertTrue(LoginRules.refusesField(.code, Sentences.told(FfiError.TwoFactorInvalid)))
        let tooMany = Sentences.told(FfiError.Unauthorized(rejection: .twoFactorAttemptsExceeded))
        XCTAssertEqual(tooMany?.key, "mobile.error.two_factor_attempts")
        XCTAssertFalse(LoginRules.refusesField(.code, tooMany))
    }

    func testOnlyAMailedCodeTakesDigitsOnly() {
        XCTAssertEqual(methods.map(LoginRules.digitsOnly), [true, false, false])
    }

    /// A call of ours: `BrowserSignInTests` and `LoginModelTests`.
    @MainActor
    func testTheFormIsLockedWhileTheCoreIsBusy() async {
        let model = AccountModel(calls: FakeAccount(), tracker: CallTracker(), log: { _ in })
        defer { model.close() }
        XCTAssertFalse(LoginRules.locked(Records.login(), model.login))
        XCTAssertTrue(LoginRules.locked(Records.login(busy: true), model.login))
    }

    func testARestoreOffersToSignOutAfterThreeSeconds() {
        XCTAssertEqual(RestoreRules.logoutAfter, .milliseconds(3000))
    }
}
