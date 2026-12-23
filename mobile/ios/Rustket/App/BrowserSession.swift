import AuthenticationServices
import RustketKit
import UIKit

/// The system's sign-in window over the app; the only file that knows AuthenticationServices.
@MainActor
final class BrowserSession: BrowserWindow {
    private var current: Opening?

    func open(
        _ address: String, scheme: String, ended: @escaping @MainActor (WindowEnd) -> Void,
        gone: @escaping @MainActor () -> Void
    ) -> Bool {
        // A CAS address is typed in by an administrator: at one that is not the web's the system would
        // end the app.
        guard let url = URL(string: address), ["http", "https"].contains(url.scheme?.lowercased()),
            let anchor = Self.keyWindow
        else { return false }
        let opening = Opening(anchor: anchor, ended: ended, gone: gone)
        guard opening.start(url, scheme: scheme) else { return false }
        current?.close()
        current = opening
        return true
    }

    func close() {
        current?.close()
    }

    /// Of the scene in front.
    private static var keyWindow: UIWindow? {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive }?
            .keyWindow
    }
}

/// One window, from its start until it has left the screen.
@MainActor
private final class Opening: NSObject, ASWebAuthenticationPresentationContextProviding {
    private let anchor: UIWindow
    /// Nil once told: what it holds is let go.
    private var gone: (@MainActor () -> Void)?
    /// Nil once told, or closed by the app.
    private var ended: (@MainActor (WindowEnd) -> Void)?
    /// Held until it has ended: it would close with its last reference.
    private var session: ASWebAuthenticationSession?
    /// What showed the page when it ended; nil: the person said no to the system's question.
    private weak var page: UIViewController?

    /// How often and how long is looked for the end of the window's animation.
    private static let step = Duration.milliseconds(50)
    private static let looks = 120

    init(anchor: UIWindow, ended: @escaping @MainActor (WindowEnd) -> Void, gone: @escaping @MainActor () -> Void) {
        self.anchor = anchor
        self.ended = ended
        self.gone = gone
    }

    func start(_ url: URL, scheme: String) -> Bool {
        // It comes on the main thread, but nobody promises that. The turn in between also keeps an end
        // from coming before the start has returned.
        let handler: @Sendable (URL?, (any Error)?) -> Void = { [weak self] url, error in
            let end = Self.end(url, error)
            Task { @MainActor in self?.hasEnded(end) }
        }
        let session: ASWebAuthenticationSession
        if #available(iOS 17.4, *) {
            session = ASWebAuthenticationSession(url: url, callback: .customScheme(scheme), completionHandler: handler)
        } else {
            session = ASWebAuthenticationSession(url: url, callbackURLScheme: scheme, completionHandler: handler)
        }
        session.presentationContextProvider = self
        // "Continue from browser" needs the session that an earlier window has left.
        session.prefersEphemeralWebBrowserSession = false
        guard session.start() else {
            ended = nil
            return false
        }
        self.session = session
        watch()
        return true
    }

    /// Ends a window that iOS has taken away without calling the handler.
    private func watch() {
        Task { [weak self] in
            await WindowWatch.run {
                guard let self, self.ended != nil else { return nil }
                let active = self.anchor.windowScene?.activationState == .foregroundActive
                return (active, self.shown != nil)
            } gone: {
                self?.wasTakenAway()
            }
        }
    }

    private func wasTakenAway() {
        let session = session
        hasEnded(.closed)
        // Whatever is left of it goes too.
        session?.cancel()
    }

    func close() {
        guard ended != nil else { return }
        ended = nil
        let session = session
        leave()
        session?.cancel()
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor { anchor }

    /// The address goes on unread.
    private nonisolated static func end(_ url: URL?, _ error: (any Error)?) -> WindowEnd {
        if let url { return .returned(url.absoluteString) }
        return (error as? ASWebAuthenticationSessionError)?.code == .canceledLogin ? .closed : .failed
    }

    private func hasEnded(_ end: WindowEnd) {
        guard let ended else { return }
        self.ended = nil
        leave()
        ended(end)
    }

    /// Waits until the window that showed the page is off the screen: its animation still runs.
    private func leave() {
        session = nil
        page = shown
        Task {
            for _ in 0..<Self.looks {
                guard let page, shown === page else { break }
                try? await Task.sleep(for: Self.step)
            }
            let gone = gone
            self.gone = nil
            gone?()
        }
    }

    /// What lies over the app's screen; an alert of the app is not the window.
    private var shown: UIViewController? {
        let shown = anchor.rootViewController?.presentedViewController
        return shown is UIAlertController ? nil : shown
    }
}
