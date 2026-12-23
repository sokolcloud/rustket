import RustketCore

/// The one place where an error becomes a sentence. The sentences are the core's; what is no
/// `FfiError` (a panic of the core arrives as such an error) reads `app.error`. A sentence may carry
/// the server's own words as its `reason`: for the screen, never for a log line.
public enum Sentences {
    public static func text(_ error: any Error) -> LocalizedText {
        (error as? FfiError).map { text($0.info()) } ?? LocalizedText(key: "app.error", args: [])
    }

    public static func text(_ info: ErrorInfo) -> LocalizedText { info.text() }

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
