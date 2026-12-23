import Foundation
import RustketCore

/// What stands between the heading of a code prompt and its field.
public struct CodeLines: Equatable, Sendable {
    /// What is asked for and where the code went.
    public let help: LocalizedText?
    /// Until when a mailed code is valid, or that it has expired.
    public let expiry: LocalizedText?
}

/// Whose account a link brings.
public struct ConfirmLines: Equatable, Sendable {
    /// With a dash when the account has none: only this name is unique on its server.
    public let user: LocalizedText
    /// The owner chooses it freely.
    public let name: LocalizedText?
}

public enum LoginText {
    public static func confirmation(_ confirmation: AccountConfirmation) -> ConfirmLines {
        func said(_ name: String?) -> String? { name.flatMap { $0.allSatisfy(\.isWhitespace) ? nil : $0 } }
        return ConfirmLines(
            user: L10n.mobile_confirm_username(username: said(confirmation.username) ?? "\u{2014}"),
            name: said(confirmation.name).map { L10n.deeplink_confirm_display_name(name: $0) })
    }

    /// Nobody is sent to an earlier mail for a code that is dead: `spent` after too many wrong ones, or
    /// expired. `time` formats the expiry in the app's language.
    public static func codeLines(
        _ prompt: TwoFactorPrompt, spent: Bool, now: Date, time: (Date) -> String
    ) -> CodeLines {
        let isEarlier = prompt.method == .email && !prompt.codeSent
        return CodeLines(
            help: isEarlier && (spent || hasExpired(prompt, now: now)) ? nil : help(prompt),
            expiry: spent ? nil : expiry(prompt, now: now, time: time))
    }

    private static func help(_ prompt: TwoFactorPrompt) -> LocalizedText {
        switch prompt.method {
        case .totp: return L10n.login_tfa_totp_help
        case .password: return L10n.login_tfa_password_help
        case .email:
            // The server still holds the code of an earlier mail and sent none now.
            guard prompt.codeSent else { return L10n.mobile_login_tfa_email_not_sent }
            guard let who = prompt.emailOrUsername else { return L10n.mobile_login_tfa_email_help_unknown }
            return L10n.login_tfa_email_help(who: who)
        }
    }

    private static func expiry(_ prompt: TwoFactorPrompt, now: Date, time: (Date) -> String) -> LocalizedText? {
        guard let expiry = expiry(prompt) else { return nil }
        return now < expiry ? L10n.mobile_login_tfa_expires(time: time(expiry)) : L10n.mobile_login_tfa_expired
    }

    /// Under the heading of the pending browser sign-in.
    public static func pending(_ completion: BrowserCompletion) -> LocalizedText {
        switch completion {
        case .deepLink, .deepLinkOrPolling: return L10n.mobile_login_pending_link
        case .polling: return L10n.mobile_login_pending_polling
        }
    }

    /// Whether "Continue from browser" and its hint show.
    public static func offersContinue(_ completion: BrowserCompletion, _ pending: BrowserPending?) -> Bool {
        completion == .deepLinkOrPolling && pending?.offerContinue == true
    }

    public static func hasExpired(_ prompt: TwoFactorPrompt, now: Date) -> Bool {
        expiry(prompt).map { now >= $0 } ?? false
    }

    private static func expiry(_ prompt: TwoFactorPrompt) -> Date? {
        guard prompt.method == .email, let ms = prompt.expiresAtMs else { return nil }
        return Date(timeIntervalSince1970: Double(ms) / 1000)
    }
}
