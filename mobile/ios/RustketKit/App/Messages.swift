import Observation
import RustketCore

public struct ShownMessage: Identifiable, Equatable, Sendable {
    public let id: Int
    public let text: LocalizedText
    /// Where "Show" leads.
    var target: PushTarget?

    /// Of the button beside it, `AppModel.show(_:)`; nil: there is none.
    public var button: LocalizedText? { target == nil ? nil : L10n.mobile_notice_show }
}

/// The short messages that belong to no screen, one on screen at a time.
@MainActor
@Observable
public final class Messages {
    /// Oldest first, at most the newest 100.
    private var waiting: [ShownMessage] = []

    @ObservationIgnored private var nextId = 0

    private static let most = 100

    init() {}

    /// The oldest.
    public var current: ShownMessage? { waiting.first }

    /// Nothing when it is gone already.
    public func close(_ id: Int) {
        waiting.removeAll { $0.id == id }
    }

    /// How long the message on screen stays; nil: while the app is not in front, and with VoiceOver, which
    /// may still be busy elsewhere, until it is closed by hand or another one waits behind it.
    public func stays(voiceOver: Bool, inFront: Bool) -> Duration? {
        guard inFront, !waiting.isEmpty, !voiceOver || waiting.count > 1 else { return nil }
        return .seconds(10)
    }

    /// The number is for `close`, when what the message says is not so any more.
    @discardableResult
    public func post(_ text: LocalizedText) -> Int { post(text, target: nil) }

    /// One with a way to the same place that waits still says it already.
    @discardableResult
    func post(_ text: LocalizedText, target: PushTarget?) -> Int {
        if target != nil, let same = waiting.first(where: { $0.text == text && $0.target == target }) { return same.id }
        let message = ShownMessage(id: nextId, text: text, target: target)
        waiting.append(message)
        nextId += 1
        if waiting.count > Self.most { waiting.removeFirst() }
        return message.id
    }
}

extension Messages: CustomReflectable {
    /// `dump` would print names and the server's words.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

enum NoticeText {
    /// The message of an account's notice; nil for one that the state shows or the account's model tells of. `server`: the workspace's label; `inBrowser`: its last sign-in was there.
    static func of(_ notice: AccountNotice, server: String, inBrowser: Bool) -> LocalizedText? {
        switch notice {
        case .loginFailed(let error):
            return loginFailed(error, server: server, inBrowser: inBrowser)
        case .tokenNotSaved: return L10n.app_token_not_saved
        case .secretsNotDeleted: return L10n.app_secrets_not_deleted
        case .signedOut, .browserLoginEnded, .loginProgress, .avatarChanged, .uploadFailed, .uploadsCut: return nil
        }
    }

    /// `inBrowser`: the last try was made there. A timeout is then the core's: it asked the server
    /// for 5 minutes, or the sign-in expired meanwhile, and the person did not finish.
    static func loginFailed(_ error: ErrorInfo, server: String, inBrowser: Bool) -> LocalizedText? {
        guard Sentences.worthTelling(error) else { return nil }
        if inBrowser, error.kind == .timeout { return L10n.mobile_notice_browser_login_timeout(server: server) }
        return L10n.mobile_notice_login_failed(error: Sentences.text(error), server: server)
    }
}
