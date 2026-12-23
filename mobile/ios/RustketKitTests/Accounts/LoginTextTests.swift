import Foundation
import RustketCore
import XCTest

@testable import RustketKit

final class LoginTextTests: XCTestCase {
    private func at(_ ms: Double) -> Date { Date(timeIntervalSince1970: ms / 1000) }

    private func lines(_ prompt: TwoFactorPrompt, spent: Bool = false, _ now: Date) -> CodeLines {
        LoginText.codeLines(prompt, spent: spent, now: now) { "T\($0.timeIntervalSince1970)" }
    }

    private func line(_ prompt: TwoFactorPrompt, _ now: Date) -> LocalizedText? { lines(prompt, now).expiry }

    func testTheHelpOfEachPrompt() {
        let expected: [(TwoFactorPrompt, LocalizedText)] = [
            (Records.prompt(.totp), L10n.login_tfa_totp_help),
            (Records.prompt(.password), L10n.login_tfa_password_help),
            (Records.prompt(), L10n.login_tfa_email_help(who: "carol@example.com")),
            (Records.prompt(who: nil), L10n.mobile_login_tfa_email_help_unknown),
            (Records.prompt(sent: false), L10n.mobile_login_tfa_email_not_sent),
        ]
        for (prompt, text) in expected {
            XCTAssertEqual(lines(prompt, at(0)).help, text)
        }
    }

    /// A name that its owner chooses freely never stands alone.
    func testTheConfirmationAlwaysNamesTheUser() {
        func lines(_ user: String?, _ name: String?) -> ConfirmLines {
            LoginText.confirmation(
                AccountConfirmation(id: 1, serverId: "a", username: user, name: name, avatarUrl: nil))
        }
        let name = L10n.deeplink_confirm_display_name(name: "Maya Chen")
        XCTAssertEqual(
            lines("maya", "Maya Chen"), ConfirmLines(user: L10n.mobile_confirm_username(username: "maya"), name: name))
        for user in [nil, "", " \n"] {
            XCTAssertEqual(
                lines(user, "Maya Chen"), ConfirmLines(user: L10n.mobile_confirm_username(username: "—"), name: name))
        }
        for name in [nil, " "] { XCTAssertNil(lines("maya", name).name) }
    }

    /// Too many wrong ones, or expired: the earlier mail is not pointed at any more.
    func testADeadCodeIsNotAskedFor() {
        let valid = L10n.mobile_login_tfa_expires(time: "T1.0")
        let expired = L10n.mobile_login_tfa_expired
        let earlier = L10n.mobile_login_tfa_email_not_sent
        let old = Records.prompt(sent: false, expires: 1000)
        let expected: [(TwoFactorPrompt, spent: Bool, now: Double, LocalizedText?, LocalizedText?)] = [
            (old, false, 999, earlier, valid),
            (old, true, 999, nil, nil),
            (old, false, 1000, nil, expired),
            (old, true, 1000, nil, nil),
            (Records.prompt(sent: false), false, 1000, earlier, nil),
            (Records.prompt(sent: false), true, 1000, nil, nil),
        ]
        for (prompt, spent, now, help, expiry) in expected {
            XCTAssertEqual(lines(prompt, spent: spent, at(now)), CodeLines(help: help, expiry: expiry))
        }
        // That a mail was sent for this prompt stays true, and the prompts without a mail change nothing.
        let mailed = L10n.login_tfa_email_help(who: "carol@example.com")
        let new = Records.prompt(expires: 1000)
        XCTAssertEqual(lines(new, at(999)), CodeLines(help: mailed, expiry: valid))
        XCTAssertEqual(lines(new, at(1000)), CodeLines(help: mailed, expiry: expired))
        for now in [999.0, 1000] {
            XCTAssertEqual(lines(new, spent: true, at(now)), CodeLines(help: mailed, expiry: nil))
        }
        for spent in [false, true] {
            XCTAssertEqual(
                lines(Records.prompt(.totp, sent: false, expires: 1000), spent: spent, at(1000)),
                CodeLines(help: L10n.login_tfa_totp_help, expiry: nil))
        }
    }

    func testTheExpiryOfAMailedCode() {
        let prompt = Records.prompt(expires: 1000)
        XCTAssertEqual(line(prompt, at(999)), L10n.mobile_login_tfa_expires(time: "T1.0"))
        XCTAssertFalse(LoginText.hasExpired(prompt, now: at(999)))
        XCTAssertEqual(line(prompt, at(1000)), L10n.mobile_login_tfa_expired)
        XCTAssertTrue(LoginText.hasExpired(prompt, now: at(1000)))
        // Not known, or no mail.
        for prompt in [
            Records.prompt(), Records.prompt(.totp, expires: 1000), Records.prompt(.password, expires: 1000),
        ] {
            XCTAssertNil(line(prompt, at(5000)))
            XCTAssertFalse(LoginText.hasExpired(prompt, now: at(5000)))
        }
    }

    func testThePendingBrowserSignIn() {
        XCTAssertEqual(LoginText.pending(.deepLink), L10n.mobile_login_pending_link)
        XCTAssertEqual(LoginText.pending(.deepLinkOrPolling), L10n.mobile_login_pending_link)
        XCTAssertEqual(LoginText.pending(.polling), L10n.mobile_login_pending_polling)
        let (flagged, plain) = (Records.pending(offersContinue: true), Records.pending())
        XCTAssertTrue(LoginText.offersContinue(.deepLinkOrPolling, flagged))
        XCTAssertFalse(LoginText.offersContinue(.deepLinkOrPolling, plain))
        XCTAssertFalse(LoginText.offersContinue(.deepLinkOrPolling, nil))
        XCTAssertFalse(LoginText.offersContinue(.deepLink, flagged))
        XCTAssertFalse(LoginText.offersContinue(.polling, flagged))
    }

    func testAnyNumberOfAServerIsATime() {
        XCTAssertFalse(LoginText.hasExpired(Records.prompt(expires: .max), now: at(0)))
        XCTAssertTrue(LoginText.hasExpired(Records.prompt(expires: .min), now: at(0)))
        XCTAssertNotNil(line(Records.prompt(expires: .max), at(0)))
    }
}
