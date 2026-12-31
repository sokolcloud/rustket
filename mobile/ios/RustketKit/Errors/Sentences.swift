import RustketCore

/// The one place where an error becomes a sentence. The sentences are the core's; what is no
/// `FfiError` (a panic of the core arrives as such an error) reads `mobile.error.internal`. A
/// sentence may carry the server's own words as its `reason`: for the screen, never for a log line.
public enum Sentences {
    public static func text(_ error: any Error) -> LocalizedText {
        (error as? FfiError).map { text($0.info()) } ?? L10n.mobile_error_internal
    }

    public static func text(_ info: ErrorInfo) -> LocalizedText { info.text() }

    /// Of what is done in a room. What the core gives as a reason there is English and says nothing to a person,
    /// and the general sentences of a refusal and of no connection speak of the sign-in.
    static func inRoom(_ info: ErrorInfo) -> LocalizedText {
        switch info.kind {
        case .server: return L10n.mobile_error_server_generic
        case .tls: return L10n.mobile_error_tls
        case .unauthorized: return L10n.mobile_refusal_other
        case .notConnected: return L10n.mobile_invite_not_connected
        default: return text(info)
        }
    }

    static func inRoom(_ error: any Error) -> LocalizedText {
        (error as? FfiError).map { inRoom($0.info()) } ?? text(error)
    }

    /// Why a photo or a film was not sent. Nil: there is no text yet that says it.
    public static func whyNotSent(_ error: PlaceError) -> LocalizedText? {
        switch error {
        case .unreadable: return L10n.mobile_send_files_read_failed
        case .unclean, .noRoom, .noFolder, .interrupted: return nil
        }
    }

    /// False for an error the person caused themselves, such as a call a newer one replaced.
    public static func worthTelling(_ error: any Error) -> Bool {
        (error as? FfiError)?.info().worthTelling() ?? true
    }

    public static func worthTelling(_ info: ErrorInfo) -> Bool { info.worthTelling() }

    /// After a sign-out that threw: nil when it was refused before anything was done, or cancelled;
    /// otherwise the account is signed out here and only the server did not confirm.
    public static func afterSignOut(_ error: any Error) -> LocalizedText? {
        guard let error = error as? FfiError else { return text(error) }
        switch error {
        case .NotSignedIn, .AccountStopped, .Cancelled: return nil
        default: return L10n.app_revoke_failed
        }
    }

    /// The sentence to show, nil when there is nothing to tell.
    public static func told(_ error: any Error) -> LocalizedText? {
        worthTelling(error) ? text(error) : nil
    }
}
