/// How the browser window ended. `returned` holds the `rocketchat://` address, unread.
public enum WindowEnd: Sendable, Unprinted {
    case returned(String)
    case closed, failed
}

/// The window over the app that shows a sign-in page and catches the address it comes back with.
@MainActor
public protocol BrowserWindow: AnyObject {
    /// False: it could not open, and neither closure runs. Else `ended` at most once (never after
    /// `close()`), then `gone` once, when nothing of the window is on screen any more.
    func open(
        _ address: String, scheme: String, ended: @escaping @MainActor (WindowEnd) -> Void,
        gone: @escaping @MainActor () -> Void
    ) -> Bool

    /// `gone` still comes.
    func close()
}
