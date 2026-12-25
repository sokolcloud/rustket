import RustketCore

/// Another address of a known server came by a link.
public struct LinkWarning: Identifiable, Equatable, Sendable, Unprinted {
    public let id: Int
    public let title, body: LocalizedText
}

/// Where a `rocketchat://` address came from: the system, or the numbered browser window of an account.
enum LinkSource: Sendable {
    case outside
    case window(serverId: String, number: Int)
}

/// What the app does with one answer about a link.
struct LinkRoute: Equatable, Sendable, Unprinted {
    struct Warning: Equatable, Sendable, Unprinted { let title, body: LocalizedText }

    /// Its state shows what follows: signed in, a code or the confirmation.
    var select: String?
    /// The address for "Add a workspace".
    var addServer: String?
    var message: LocalizedText?
    /// Comes alone.
    var warning: Warning?
    /// The link names a room of the selected workspace.
    var room: RoomRequest?
    /// The account whose browser sign-in can no longer finish.
    var cancelLogin: String?

    /// More than a message.
    var leadsAway: Bool { select != nil || addServer != nil || warning != nil }
}

enum LinkRouter {
    /// `address` gives the configured address of a server id.
    static func route(_ outcome: LinkOutcome, address: (String) -> String) -> LinkRoute {
        switch outcome {
        case .login(let id, _): return LinkRoute(select: id)
        case .confirmAccount(let confirmation): return LinkRoute(select: confirmation.serverId)
        case .loginCancelled(let id): return LinkRoute(select: id, message: L10n.deeplink_duplicate_token)
        case .authError(let id, let reason):
            return LinkRoute(select: id, message: L10n.mobile_link_auth_error(error: reason))
        case .openRoom(let id, let rid, let path, let message):
            return LinkRoute(select: id, room: RoomRequest(server: id, rid: rid, path: path, message: message))
        case .offerAddServer(let url): return LinkRoute(addServer: url)
        case .otherOrigin(let id, let url):
            return LinkRoute(
                warning: .init(
                    title: L10n.deeplink_other_origin_title,
                    body: L10n.deeplink_other_origin_body(link: url, server: address(id))))
        case .unsupported: return LinkRoute(message: L10n.app_url_refused)
        case .ignored: return LinkRoute()
        }
    }

    /// The link's call failed. For good: the browser sign-in it `meant` ends; nil: which one is not clear,
    /// or it has ended, and nobody's is touched. Then it is told only while no other sign-in goes on that
    /// the sentence could be taken for. For now: it is only told.
    static func failed(_ error: ErrorInfo, meant: String?, othersGoOn: Bool) -> LinkRoute {
        guard Sentences.worthTelling(error) else { return LinkRoute() }
        if error.transient() { return LinkRoute(message: Sentences.text(error)) }
        if meant == nil, othersGoOn { return LinkRoute() }
        return LinkRoute(
            select: meant, message: L10n.mobile_link_browser_login_failed(error: Sentences.text(error)),
            cancelLogin: meant)
    }

    /// The account to show for an outcome of a sign-in that came as a notice of the account `id`.
    static func progress(_ outcome: LoginOutcome, of id: String) -> String {
        switch outcome {
        case .signedIn, .twoFactorRequired: return id
        case .confirmAccount(let confirmation): return confirmation.serverId
        }
    }
}

/// What the browser window of a sign-in brought.
enum WindowAnswer: Sendable, Unprinted {
    /// By the person, or by us.
    case closed
    /// It could not show the page.
    case failed
    /// A link that is still being looked at.
    case waiting
    case outcome(LinkOutcome)
    /// The link's call failed.
    case error(ErrorInfo)
}

/// What follows once the window is gone.
enum AfterWindow: Equatable, Sendable, Unprinted {
    /// The state shows it.
    case nothing
    case wait
    /// The sign-in, if there still is one, goes on; the sentence, if any, stands at it.
    case stay(LocalizedText?)
    /// Nothing can come any more: back to the form, with the sentence.
    case cancel(LocalizedText?)
}

enum BrowserRules {
    /// Whether the account's state still lets `pending` stand. A state older than the sign-in cannot say
    /// that it has ended.
    static func stillPending(_ pending: BrowserPending, revision: UInt64, browser: BrowserCompletion?) -> Bool {
        browser != nil || revision < pending.sinceRevision
    }

    /// Whether the address of a sign-in is still to be opened: `pending` is the account's sign-in of now.
    static func stillOpens(
        _ address: String, pending: BrowserPending?, revision: UInt64, browser: BrowserCompletion?
    ) -> Bool {
        guard let pending, pending.address == address else { return false }
        return stillPending(pending, revision: revision, browser: browser)
    }

    /// Whether the state itself shows what follows: something is asked, or the sign-in is over. Then the
    /// window has no use any more.
    static func isDecided(_ login: LoginScreen?, pending: BrowserPending?, revision: UInt64) -> Bool {
        guard let login, let pending else { return true }
        return login.confirmation != nil || login.twoFactor != nil
            || !stillPending(pending, revision: revision, browser: login.browser)
    }

    /// `login`: nil when the account is not signed out; `id` and `address`: of the window's account.
    static func afterWindow(
        _ answer: WindowAnswer, login: LoginScreen?, pending: BrowserPending?, revision: UInt64, id: String,
        address: String
    ) -> AfterWindow {
        guard let login, login.confirmation == nil, login.twoFactor == nil else { return .nothing }
        if case .waiting = answer { return .wait }
        guard let pending, !isDecided(login, pending: pending, revision: revision) else {
            return sentenceOfTheEnd(answer, id: id).map { .stay($0) } ?? .nothing
        }
        let sentence = sentence(answer, id: id, address: address)
        switch (answer, login.browser) {
        case (.failed, _): return .cancel(sentence)
        case (.error(let error), _) where error.transient(): return .stay(sentence)
        // The page may be done and the poll not yet.
        case (_, .polling?): return .stay(sentence)
        case (_, .deepLinkOrPolling?) where pending.offerContinue: return .stay(sentence)
        default: return .cancel(sentence)
        }
    }

    /// Of a link that ended the sign-in itself: the state does not say why.
    private static func sentenceOfTheEnd(_ answer: WindowAnswer, id: String) -> LocalizedText? {
        switch answer {
        case .error(let error): return sentence(error)
        case .outcome(.loginCancelled(id)): return L10n.deeplink_duplicate_token
        case .outcome, .closed, .failed, .waiting: return nil
        }
    }

    private static func sentence(_ answer: WindowAnswer, id: String, address: String) -> LocalizedText? {
        switch answer {
        case .closed, .waiting: return nil
        case .failed: return L10n.mobile_login_no_browser
        case .error(let error): return sentence(error)
        case .outcome(.loginCancelled(id)): return L10n.deeplink_duplicate_token
        case .outcome(.authError(id, let reason)): return L10n.mobile_link_auth_error(error: reason)
        case .outcome: return L10n.mobile_login_not_returned(server: address)
        }
    }

    private static func sentence(_ error: ErrorInfo) -> LocalizedText? {
        guard Sentences.worthTelling(error) else { return nil }
        let text = Sentences.text(error)
        return error.transient() ? text : L10n.mobile_link_browser_login_failed(error: text)
    }
}
