/// The button that started a browser sign-in.
public enum BrowserChoice: Hashable, Sendable, Unprinted {
    /// "Sign in with browser": the server's web app.
    case webApp
    /// By its name.
    case service(String)
}

/// A browser sign-in that this app started.
public struct BrowserPending: Sendable, Unprinted {
    /// The server may not hand this one back: the panel has "Continue from browser".
    public let offerContinue: Bool
    /// Can carry a credential.
    let address: String
    let scheme: String
    /// Nil: the web app.
    let service: String?
    /// The account's revision when the call that began it had returned.
    let sinceRevision: UInt64
}
