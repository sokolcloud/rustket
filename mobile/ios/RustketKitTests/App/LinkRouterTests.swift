import RustketCore
import XCTest

@testable import RustketKit

/// Every answer about a link to what the app does, and what follows a browser window.
final class LinkRouterTests: XCTestCase {
    private let confirmation = Records.confirmation(9, server: "s2")
    private let refused = ErrorInfo(kind: .unauthorized(rejection: .invalidCredentials), reason: nil)
    private let passing: [ErrorKind] = [.network, .timeout, .server, .rateLimited(retryAfterMs: 1000)]

    private func route(_ outcome: LinkOutcome) -> LinkRoute {
        LinkRouter.route(outcome) { "https://\($0).example.com" }
    }

    // The routes

    func testAnOutcomeOfASignInShowsItsAccount() {
        let outcomes: [LoginOutcome] = [
            .signedIn, .twoFactorRequired(prompt: Records.prompt()), .confirmAccount(confirmation: confirmation),
        ]
        for outcome in outcomes {
            XCTAssertEqual(route(.login(serverId: "s1", outcome: outcome)), LinkRoute(select: "s1"))
        }
        XCTAssertEqual(route(.confirmAccount(confirmation: confirmation)), LinkRoute(select: "s2"))
        // The same as a notice.
        XCTAssertEqual(LinkRouter.progress(outcomes[0], of: "s1"), "s1")
        XCTAssertEqual(LinkRouter.progress(outcomes[1], of: "s1"), "s1")
        XCTAssertEqual(LinkRouter.progress(outcomes[2], of: "s1"), "s2")
    }

    func testASecondLinkAndAnErrorOfThePageAreTold() {
        XCTAssertEqual(
            route(.loginCancelled(serverId: "s1")), LinkRoute(select: "s1", message: L10n.deeplink_duplicate_token))
        XCTAssertEqual(
            route(.authError(serverId: "s1", reason: "access_denied")),
            LinkRoute(select: "s1", message: L10n.mobile_link_auth_error(error: "access_denied")))
    }

    func testARoomShowsItsWorkspace() {
        let room = route(.openRoom(serverId: "s1", rid: "R1", path: "channel/general", messageId: "M1"))
        let request = RoomRequest(server: "s1", rid: "R1", path: "channel/general", message: "M1")
        XCTAssertEqual(room, LinkRoute(select: "s1", room: request))
    }

    func testAnUnknownServerAnotherAddressAnInviteAndNothing() {
        XCTAssertEqual(
            route(.offerAddServer(url: "https://chat.example.com")), LinkRoute(addServer: "https://chat.example.com"))
        let warning = LinkRoute.Warning(
            title: L10n.deeplink_other_origin_title,
            body: L10n.deeplink_other_origin_body(link: "http://s1.example.com:8080", server: "https://s1.example.com"))
        XCTAssertEqual(
            route(.otherOrigin(serverId: "s1", url: "http://s1.example.com:8080")), LinkRoute(warning: warning))
        XCTAssertEqual(route(.unsupported), LinkRoute(message: L10n.app_url_refused))
        XCTAssertEqual(route(.ignored), LinkRoute())
    }

    func testALinkRefusedForGoodEndsTheSignInItMeant() {
        let route = LinkRouter.failed(refused, meant: "s1", othersGoOn: true)
        XCTAssertEqual(route.cancelLogin, "s1")
        XCTAssertEqual(route.select, "s1")
        XCTAssertEqual(route.message, L10n.mobile_link_browser_login_failed(error: Sentences.text(refused)))
        XCTAssertEqual(LinkRouter.failed(refused, meant: nil, othersGoOn: true), LinkRoute())
        XCTAssertEqual(
            LinkRouter.failed(refused, meant: nil, othersGoOn: false), LinkRoute(message: route.message))
    }

    func testALinkThatFailedForNowIsOnlyTold() {
        for kind in passing {
            let error = ErrorInfo(kind: kind, reason: nil)
            for (meant, othersGoOn) in [("s1", true), (nil, true), (nil, false)] {
                XCTAssertEqual(
                    LinkRouter.failed(error, meant: meant, othersGoOn: othersGoOn),
                    LinkRoute(message: Sentences.text(error)))
            }
        }
        let cancelled = ErrorInfo(kind: .cancelled, reason: nil)
        XCTAssertEqual(LinkRouter.failed(cancelled, meant: "s1", othersGoOn: false), LinkRoute())
    }

    // The sign-in that is pending

    func testAnAddressOpensOnlyWhileItsSignInIsPending() {
        let pending = Records.pending()
        func opens(_ address: String, _ pending: BrowserPending?, _ revision: UInt64, _ browser: BrowserCompletion?)
            -> Bool
        {
            BrowserRules.stillOpens(address, pending: pending, revision: revision, browser: browser)
        }
        XCTAssertTrue(opens(pending.address, pending, 3, .deepLink))
        XCTAssertFalse(opens(pending.address, pending, 3, nil))
        XCTAssertFalse(opens(pending.address, pending, 4, nil))
        XCTAssertFalse(opens("https://chat.example.com/older", pending, 3, .deepLink))
        XCTAssertFalse(opens(pending.address, nil, 3, .deepLink))
        // A state from before the sign-in cannot end it.
        XCTAssertTrue(opens(pending.address, pending, 2, nil))
        XCTAssertTrue(BrowserRules.stillPending(pending, revision: 2, browser: nil))
        XCTAssertFalse(BrowserRules.stillPending(pending, revision: 3, browser: nil))
    }

    func testTheWindowHasNoUseOnceTheStateShowsWhatFollows() {
        let pending = Records.pending()
        func decided(_ login: LoginScreen?, _ revision: UInt64 = 3) -> Bool {
            BrowserRules.isDecided(login, pending: pending, revision: revision)
        }
        XCTAssertFalse(decided(Records.login(browser: .polling)))
        XCTAssertFalse(decided(Records.login(), 2))
        XCTAssertTrue(decided(Records.login()))
        XCTAssertTrue(decided(nil))
        XCTAssertTrue(decided(Records.login(prompt: Records.prompt(), browser: .deepLink)))
        XCTAssertTrue(decided(Records.login(browser: .deepLink, confirmation: confirmation)))
        XCTAssertTrue(BrowserRules.isDecided(Records.login(browser: .deepLink), pending: nil, revision: 3))
    }

    // After the window: the table of the sign-in guide, a test for each line

    private static let address = "https://chat.example.com"
    private let notReturned = L10n.mobile_login_not_returned(server: LinkRouterTests.address)

    private func after(
        _ answer: WindowAnswer, _ login: LoginScreen?, flagged: Bool = false, pending: Bool = true
    ) -> AfterWindow {
        BrowserRules.afterWindow(
            answer, login: login, pending: pending ? Records.pending(offersContinue: flagged) : nil, revision: 3,
            id: "s1", address: Self.address)
    }

    private var everyAnswer: [WindowAnswer] {
        [
            .closed, .failed, .waiting, .outcome(.ignored), .error(refused),
            .error(ErrorInfo(kind: .network, reason: nil)),
        ]
    }

    func testWhatTheStateShowsNeedsNothing() {
        for answer in everyAnswer {
            XCTAssertEqual(after(answer, nil), .nothing)
            XCTAssertEqual(after(answer, Records.login(prompt: Records.prompt(), browser: .deepLink)), .nothing)
            XCTAssertEqual(after(answer, Records.login(browser: .deepLink, confirmation: confirmation)), .nothing)
        }
        for answer in [WindowAnswer.closed, .failed, .outcome(.ignored)] {
            XCTAssertEqual(after(answer, Records.login()), .nothing)
            XCTAssertEqual(after(answer, Records.login(), pending: false), .nothing)
        }
    }

    /// The core ended the sign-in with the failure: only this tells why.
    func testAFailureOfASignInThatIsOverIsTold() {
        let sentence = L10n.mobile_link_browser_login_failed(error: Sentences.text(refused))
        XCTAssertEqual(after(.error(refused), Records.login(), pending: false), .stay(sentence))
        XCTAssertEqual(after(.error(refused), Records.login()), .stay(sentence))
        XCTAssertEqual(
            after(.outcome(.loginCancelled(serverId: "s1")), Records.login(), pending: false),
            .stay(L10n.deeplink_duplicate_token))
        XCTAssertEqual(after(.error(ErrorInfo(kind: .cancelled, reason: nil)), Records.login()), .nothing)
    }

    func testALinkStillLookedAtIsWaitedFor() {
        for browser in [BrowserCompletion.deepLink, .polling, .deepLinkOrPolling] {
            XCTAssertEqual(after(.waiting, Records.login(browser: browser), flagged: true), .wait)
        }
        XCTAssertEqual(after(.waiting, Records.login(), pending: false), .wait)
    }

    func testAFailureForNowKeepsTheSignIn() {
        for kind in passing {
            let error = ErrorInfo(kind: kind, reason: nil)
            for browser in [BrowserCompletion.deepLink, .polling, .deepLinkOrPolling] {
                XCTAssertEqual(after(.error(error), Records.login(browser: browser)), .stay(Sentences.text(error)))
            }
        }
    }

    func testAPolledSignInAndAFlaggedOneGoOn() {
        for (browser, flagged) in [(BrowserCompletion.polling, false), (.deepLinkOrPolling, true)] {
            let login = Records.login(browser: browser)
            XCTAssertEqual(after(.closed, login, flagged: flagged), .stay(nil))
            XCTAssertEqual(after(.outcome(.ignored), login, flagged: flagged), .stay(notReturned))
        }
    }

    func testAnyOtherSignInEnds() {
        for browser in [BrowserCompletion.deepLink, .deepLinkOrPolling] {
            XCTAssertEqual(after(.closed, Records.login(browser: browser)), .cancel(nil))
        }
        // The flag is SAML's alone.
        XCTAssertEqual(after(.closed, Records.login(browser: .deepLink), flagged: true), .cancel(nil))
    }

    func testAWindowThatCouldNotShowThePageEndsEverySignIn() {
        for browser in [BrowserCompletion.deepLink, .polling, .deepLinkOrPolling] {
            XCTAssertEqual(
                after(.failed, Records.login(browser: browser), flagged: true), .cancel(L10n.mobile_login_no_browser))
        }
    }

    func testTheSentenceOfEachAnswer() {
        let login = Records.login(browser: .deepLink)
        let failed = L10n.mobile_link_browser_login_failed(error: Sentences.text(refused))
        XCTAssertEqual(after(.error(refused), login), .cancel(failed))
        XCTAssertEqual(
            after(.outcome(.authError(serverId: "s1", reason: "denied")), login),
            .cancel(L10n.mobile_link_auth_error(error: "denied")))
        let others: [LinkOutcome] = [
            .ignored, .unsupported, .offerAddServer(url: "x"), .otherOrigin(serverId: "s1", url: "x"),
            .openRoom(serverId: "s1", rid: nil, path: nil, messageId: nil),
            // Of another account: its words are not this one's.
            .authError(serverId: "s2", reason: "denied"), .login(serverId: "s2", outcome: .signedIn),
            .confirmAccount(confirmation: confirmation), .loginCancelled(serverId: "s2"),
        ]
        for outcome in others {
            XCTAssertEqual(after(.outcome(outcome), login), .cancel(notReturned))
        }
    }

    // Nothing printed

    func testNoValueHoldsAnAddressWhenPrinted() {
        let secret = "inventedToken0123"
        let text = LocalizedText(key: "x", args: [TextArg(name: "a", value: .text(value: secret))])
        let values: [Any] = [
            WindowEnd.returned(secret), WindowAnswer.outcome(.offerAddServer(url: secret)),
            WindowAnswer.error(ErrorInfo(kind: .server, reason: secret)), AfterWindow.stay(text),
            LinkRoute(addServer: secret, message: text), LinkRoute.Warning(title: text, body: text),
            LinkWarning(id: 1, title: text, body: text), Records.pending(secret), BrowserChoice.service(secret),
        ]
        for value in values {
            var printed = "\(value)" + String(reflecting: value) + String(describing: Optional(value))
            dump(value, to: &printed)
            dump([value], to: &printed)
            XCTAssertFalse(printed.contains(secret), "\(type(of: value))")
        }
    }
}
