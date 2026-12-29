import Foundation
import Observation
import RustketCore

/// The sign-in of one account: the calls of its screen and what they told. A second factor that the
/// server asks for shows in the account's `state.login`. No password and no code is kept here.
///
/// A sign-in in the browser: `begin` asks the core for the address, the window of `BrowserDriver`
/// shows it, and once that is gone and its link was looked at `BrowserRules.afterWindow` decides
/// whether the sign-in goes on. As soon as the state shows what follows, the window is closed.
@MainActor
@Observable
public final class LoginModel {
    /// The user name in the form, for whoever comes back to it. Only in memory, never in a log; gone once the account
    /// is signed in, signed out or removed.
    public private(set) var user = ""
    /// Of the last call; gone with `cancel()` and once the account is signed in.
    public private(set) var error: LocalizedText?
    /// Grows with each failure told in `error`: the same sentence twice is two events.
    public private(set) var tries = 0
    /// Grows with each ended reload of the options.
    public private(set) var optionsTries = 0
    /// The calls of the sign-in under way, the options' reload included.
    public private(set) var inFlight = 0
    /// The options' reload is one of them.
    public private(set) var reloading = false
    /// A new mail is under way; it locks nothing.
    public private(set) var resending = false
    /// The server takes no code of the last mail any more: too many were wrong.
    public private(set) var codeIsSpent = false
    /// Grows when a code prompt appears, its method changes or another one follows a right code.
    public private(set) var round = 0
    /// Of ours, while the account's state still shows it.
    public private(set) var browser: BrowserPending?
    /// From the tap until the window is gone: which button is busy.
    public private(set) var choice: BrowserChoice?
    /// The link that the window gave back is being looked at.
    public var returning: Bool {
        if case .waiting? = visit?.answer { true } else { false }
    }
    /// The form stays while a browser sign-in is pending: from the tap until its first window is gone,
    /// and from its cancelling until the state says that it is over.
    private(set) var hidesBrowser = false

    /// The window of this account, until it is decided what follows it.
    private var visit: Visit?

    /// Whether the last sign-in that began was one in the browser.
    @ObservationIgnored private(set) var lastInBrowser = false
    @ObservationIgnored let serverId: String

    private struct Visit {
        let number: Int
        var answer: WindowAnswer?
        var isGone = false
    }

    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private let windows: BrowserDriver
    @ObservationIgnored private let address: @MainActor () -> String
    @ObservationIgnored private let readState: @MainActor () -> Void
    @ObservationIgnored private let onLink: @MainActor (String, Int) -> Void
    @ObservationIgnored private let tell: @MainActor (LocalizedText) -> Void
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any AccountCalls)?
    /// As the account shows it.
    @ObservationIgnored private var login: LoginScreen?
    @ObservationIgnored private var revision: UInt64 = 0
    /// Grows when the person cancels and when the account is signed in: what a call from before
    /// brings after that is not told.
    @ObservationIgnored private var attempt = 0

    /// `address` gives the workspace's; `readState` brings the account's state up to date and `show` here;
    /// `onLink` gets what the window gave back, with its number; `tell` posts a message.
    init(
        calls: any AccountCalls, tracker: CallTracker, windows: BrowserDriver, state: AccountSnapshot,
        address: @escaping @MainActor () -> String, readState: @escaping @MainActor () -> Void,
        onLink: @escaping @MainActor (String, Int) -> Void,
        tell: @escaping @MainActor (LocalizedText) -> Void, log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.tracker = tracker
        self.windows = windows
        self.address = address
        self.readState = readState
        self.onLink = onLink
        serverId = calls.serverId()
        self.tell = tell
        self.log = log
        show(state)
    }

    /// The field may still write while the form goes: then it is not taken.
    public func setUser(_ value: String) {
        guard calls != nil, login != nil else { return }
        user = value
    }

    /// The person signs out.
    func forgetUser() { user = "" }

    /// The name is trimmed, the password sent as typed.
    public func signIn(user: String, password: String) async {
        let user = user.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let calls, !locked, !user.isEmpty, !password.isEmpty else { return }
        lastInBrowser = false
        await run("sign-in failed") { try await calls.loginPassword(user: user, password: password) }
    }

    /// Trimmed, unless the prompt asks for the password.
    public func submitCode(_ code: String) async {
        let isPassword = login?.twoFactor?.method == .password
        let code = isPassword ? code : code.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let calls, !locked, !code.isEmpty else { return }
        let answered = round
        let outcome = await run("code not accepted") { try await calls.submitTwoFactorCode(code) }
        // Right, but the server asks for one more.
        if case .twoFactorRequired? = outcome, round == answered { startRound() }
    }

    /// One at a time, also while a code is checked.
    public func resendCode() async {
        guard let calls, !resending else { return }
        error = nil
        resending = true
        let started = attempt
        var failure: (any Error)?
        do {
            try await tracker.run { try await calls.resendEmailCode() }
        } catch {
            log("no new code: \(ErrorName.of(error))")
            failure = error
        }
        guard self.calls != nil else { return }
        readState()
        // Otherwise the round is over, and the flag may be another one's.
        guard started == attempt else { return }
        resending = false
        if let failure {
            show(failure)
        } else {
            // The old code was used up while the mail was on its way: that is over too.
            if codeIsSpent { error = nil }
            codeIsSpent = false
            tell(L10n.login_tfa_resent)
        }
    }

    /// A failure shows in `state.login?.optionsError` only.
    public func reloadOptions() async {
        guard let calls, !locked else { return }
        error = nil
        inFlight += 1
        reloading = true
        do {
            _ = try await tracker.run { try await calls.reloadLoginOptions() }
        } catch {
            log("login options not loaded: \(ErrorName.of(error))")
        }
        guard self.calls != nil else { return }
        inFlight -= 1
        reloading = false
        optionsTries += 1
        readState()
    }

    /// Ends the round, whatever is under way.
    public func cancel() {
        guard let calls else { return }
        calls.cancelLogin()
        endAttempt()
        browser = nil
        choice = nil
        visit = nil
        windows.close(for: self)
        // The core ends it a moment later.
        hidesBrowser = login?.browser != nil
        readState()
    }

    // In the browser

    /// Nil: the server's web app.
    public func begin(_ service: LoginService?) async {
        await begin(
            service?.name, service.map { .service($0.name) } ?? .webApp,
            offerContinue: service?.offerBrowserContinue == true)
    }

    /// The server's web app takes the place of the pending sign-in: it is signed in there already.
    public func continueFromBrowser() async {
        guard browser?.offerContinue == true else { return }
        await begin(nil, .webApp, offerContinue: false)
    }

    /// Not while a link is looked at, another workspace's too: it may be for this same sign-in, and its answer would
    /// close the window under the person. Every other step begins a sign-in of its own, or ends this one.
    public var canOpenAgain: Bool { browser != nil && !locked && windows.linksUnderWay == 0 }

    /// The same address once more.
    public func openAgain() {
        guard calls != nil, canOpenAgain else { return }
        error = nil
        windows.open(for: self)
    }

    /// Whether the account that a link brought is the person's own. Refusing works whatever the core does.
    public func confirm(_ id: UInt64, accept: Bool) async {
        guard let calls, inFlight == 0 else { return }
        await run("account not confirmed") {
            do {
                return try await calls.confirmAccount(id: id, accept: accept)
            } catch FfiError.Cancelled where !accept {
                // The answer to a refusal.
                return nil
            }
        }
    }

    private func begin(_ service: String?, _ choice: BrowserChoice, offerContinue: Bool) async {
        guard let calls, !locked, let login else { return }
        hidesBrowser = LoginRules.panel(login, self) == .form
        self.choice = choice
        error = nil
        inFlight += 1
        let started = attempt
        do {
            let request = try await tracker.run { try await calls.beginBrowserLogin(service: service) }
            guard self.calls != nil else { return }
            inFlight -= 1
            lastInBrowser = true
            readState()
            guard started == attempt else {
                self.choice = nil
                hidesBrowser = false
                // The core may have cancelled before it began.
                if self.login?.browser != nil { cancel() } else { windows.settled() }
                return
            }
            browser = BrowserPending(
                offerContinue: offerContinue, address: request.url, scheme: request.callbackScheme, service: service,
                sinceRevision: revision)
            windows.open(for: self)
        } catch {
            log("browser sign-in not begun: \(ErrorName.of(error))")
            guard self.calls != nil else { return }
            inFlight -= 1
            readState()
            self.choice = nil
            // Cancelled meanwhile: it goes with the state.
            hidesBrowser = started != attempt && self.login?.browser != nil
            if started == attempt { show(error) }
            windows.settled()
        }
    }

    /// The core's answer to the link of the window `number`; the state was read after it.
    func answered(_ answer: WindowAnswer, of number: Int) {
        guard calls != nil, visit?.number == number else { return }
        visit?.answer = answer
        decide()
    }

    /// A code or the confirmation.
    var isAsked: Bool { login?.confirmation != nil || login?.twoFactor != nil }

    /// Whether the state shows what follows a browser sign-in: signed in, or something is asked.
    var hasFollowed: Bool { login == nil || isAsked }

    /// Signed in, and not just now by a window that is still up.
    var isSettled: Bool { login == nil && choice == nil && visit == nil }

    /// The core has ended the sign-in under its window, and nothing follows it.
    var isCutOff: Bool { visit != nil && !returning && browser == nil && !hasFollowed }

    private func decide() {
        guard let calls, let visit, visit.isGone, let answer = visit.answer else { return }
        readState()
        let next = BrowserRules.afterWindow(
            answer, login: login, pending: browser, revision: revision, id: serverId, address: address())
        if next == .wait { return }
        self.visit = nil
        switch next {
        case .nothing, .wait: break
        case .stay(let sentence): tellFailure(sentence)
        case .cancel(let sentence): giveUp(calls, sentence)
        }
    }

    private func giveUp(_ calls: any AccountCalls, _ sentence: LocalizedText?) {
        cancel()
        tellFailure(sentence)
    }

    /// The account's state, each time it is shown.
    func show(_ state: AccountSnapshot) {
        let before = login?.twoFactor?.method
        let question = login?.confirmation?.id
        let completion = login?.browser
        login = state.login
        revision = state.revision
        if let browser, !BrowserRules.stillPending(browser, revision: revision, browser: login?.browser) {
            self.browser = nil
            error = nil
            // Its time is over: no notice says so of one that comes back by a link. When a link from outside
            // is looked at, that one may have ended it, and its answer tells.
            if isCutOff, visit?.answer == nil, completion == .deepLink, case .signedOut = state.phase,
                windows.linksUnderWay == 0
            {
                tell(L10n.mobile_notice_browser_login_timeout(server: address()))
            }
        }
        // What was told of an earlier link does not stand at the question of this one.
        if let id = login?.confirmation?.id, id != question { error = nil }
        if login?.browser == nil, choice == nil { hidesBrowser = false }
        if BrowserRules.isDecided(login, pending: browser, revision: revision) { windows.close(for: self) }
        let method = login?.twoFactor?.method
        if method != before {
            // What was told of the last prompt is not about this one, nor about the form.
            error = nil
            if method == nil { codeIsSpent = false } else { startRound() }
        }
        switch state.phase {
        case .signedIn, .suspended:
            endAttempt()
            forgetUser()
        case .signedOut, .restoring, .waitingForSecrets, .failed: break
        }
    }

    /// What is under way runs to its end; its answer changes nothing any more.
    func close() {
        calls = nil
        forgetUser()
        visit = nil
        choice = nil
        windows.close(for: self)
    }

    /// Without the core's own `busy`.
    var isLocked: Bool { inFlight > 0 || choice != nil || returning || isCovered }

    /// The browser window lies over the app.
    var isCovered: Bool { windows.isUp }

    private var locked: Bool {
        guard let login else { return isLocked }
        return LoginRules.locked(login, self)
    }

    private func startRound() {
        round += 1
        codeIsSpent = false
    }

    /// Nil: failed, or closed meanwhile.
    @discardableResult
    private func run(
        _ failed: String, _ call: @Sendable () async throws -> LoginOutcome?
    ) async -> LoginOutcome? {
        error = nil
        inFlight += 1
        let started = attempt
        var outcome: LoginOutcome?
        var failure: (any Error)?
        do {
            outcome = try await tracker.run(call)
        } catch {
            log("\(failed): \(ErrorName.of(error))")
            failure = error
        }
        guard calls != nil else { return nil }
        inFlight -= 1
        // The state first: it may say that the account is signed in all the same.
        readState()
        if let failure, started == attempt { show(failure) }
        return outcome
    }

    private func show(_ failure: any Error) {
        // The round was over before the call: the state shows the form.
        if case .NoLoginInProgress? = failure as? FfiError { return }
        guard let sentence = Sentences.told(failure) else { return }
        tellFailure(sentence)
        // Another failure in between, as a lost network, brings no code back to life.
        switch failure as? FfiError {
        case .Unauthorized(rejection: .twoFactorAttemptsExceeded): codeIsSpent = true
        case .TwoFactorInvalid: codeIsSpent = false
        default: break
        }
    }

    private func tellFailure(_ sentence: LocalizedText?) {
        guard let sentence else { return }
        error = sentence
        tries += 1
    }

    private func endAttempt() {
        attempt += 1
        error = nil
        codeIsSpent = false
        resending = false
    }
}

extension LoginModel: WindowOwner {
    func page() -> BrowserPending? {
        guard calls != nil, let browser,
            BrowserRules.stillOpens(browser.address, pending: browser, revision: revision, browser: login?.browser),
            !BrowserRules.isDecided(login, pending: browser, revision: revision)
        else { return nil }
        return browser
    }

    func windowOpened(_ number: Int) { visit = Visit(number: number) }

    func windowNotOpened(failed: Bool) {
        visit = nil
        choice = nil
        guard let calls else { return }
        if failed {
            giveUp(calls, L10n.mobile_login_no_browser)
        } else {
            hidesBrowser = false
            windows.settled()
        }
    }

    func windowEnded(_ end: WindowEnd) {
        guard calls != nil, let visit else { return }
        switch end {
        case .closed: self.visit?.answer = .closed
        case .failed: self.visit?.answer = .failed
        case .returned(let link):
            self.visit?.answer = .waiting
            onLink(link, visit.number)
        }
    }

    func windowGone() {
        guard calls != nil else { return }
        choice = nil
        // After `cancel()` it goes with the state.
        if visit != nil { hidesBrowser = false }
        visit?.isGone = true
        decide()
    }
}

extension LoginModel: CustomReflectable {
    /// `dump` would print the user's address in the prompt.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
