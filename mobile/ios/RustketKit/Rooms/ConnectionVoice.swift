import Observation
import RustketCore

/// What a person has to know of the connection.
public enum ConnectionKind: Hashable, Sendable {
    case online, connecting, lost, failed
    /// Suspended, signed out, restoring: no session is expected.
    case quiet

    static func of(_ state: AccountSnapshot) -> ConnectionKind {
        guard state.phase == .signedIn else { return .quiet }
        switch state.connection {
        case .online: return .online
        case .connecting: return .connecting
        case .offline, .reconnecting: return .lost
        case .failed: return .failed
        }
    }

    /// Attempts and seconds are never in it.
    fileprivate func sentence(_ state: AccountSnapshot) -> LocalizedText? {
        switch self {
        case .online: return L10n.mobile_connection_online
        case .connecting: return L10n.connection_connecting
        case .lost: return L10n.mobile_connection_lost
        case .failed: return state.connection.line(suspended: false, elapsedMs: 0).text
        case .quiet: return nil
        }
    }
}

/// What a person was told of one account's connection. A state is offered to `next` once its `key` held
/// for `Key.wait`.
@MainActor
@Observable
public final class ConnectionSaid {
    /// While it stays equal the wait goes on: other states of a busy account do not start it again.
    public struct Key: Equatable, Sendable, Unprinted {
        public let kind: ConnectionKind
        public let sentence: LocalizedText?
        /// As long as it must hold before it is said; nil: nothing is judged.
        public let wait: Duration?
        /// Each starts the wait anew.
        let taps: Int
    }

    /// How far the try of a tap on "Retry" is; `ended`: its outcome is not judged yet.
    private enum Asked { case no, tapped, runs, ended }

    /// The taps on "Retry": the state after one is judged again, also when it never changed.
    private var taps = 0
    /// The last thing said that is not over; nil: connected, as far as the person knows.
    @ObservationIgnored private var told: (kind: ConnectionKind, sentence: LocalizedText?)?
    @ObservationIgnored private var asked = Asked.no

    init() {}

    /// Asked for each state as it comes; the same one gives the same answer. It waits as long as the strip.
    /// After a tap nothing is judged while the try runs, and its end is said after a moment. Nor before the
    /// first repeat after a loss, whose begin starts the wait: most losses heal in it.
    public func key(_ state: AccountSnapshot) -> Key {
        var runs = false
        var isFirst = false
        if state.phase == .signedIn, case .reconnecting(let attempt, let ms, _) = state.connection {
            runs = ms == nil
            isFirst = attempt <= 1
        }
        if runs, asked == .tapped { asked = .runs }
        if !runs, asked == .runs { asked = .ended }
        if asked != .no { isFirst = false }
        let kind = ConnectionKind.of(state)
        let wait: Duration?
        if kind == .online {
            // True at once, also while saved data is still on screen.
            wait = .zero
        } else if asked == .runs || isFirst && !runs {
            wait = nil
        } else {
            let delay = ListRules.stripDelay(state)
            wait = asked == .no ? delay : max(delay, ListRules.quiet)
        }
        return Key(kind: kind, sentence: kind.sentence(state), wait: wait, taps: taps)
    }

    /// The sentence to say; nil: nothing is said.
    public func next(_ key: Key) -> LocalizedText? {
        // What was said still stands when the app comes back.
        if key.kind == .quiet { return nil }
        asked = .no
        let before = told
        if key.kind == .online {
            told = nil
            return before == nil ? nil : key.sentence
        }
        let isSame = before?.kind == key.kind && (key.kind != .failed || before?.sentence == key.sentence)
        // A lost connection is tried again by itself every few seconds: still lost.
        if isSame || key.kind == .connecting && before?.kind == .lost { return nil }
        told = (key.kind, key.sentence)
        return key.sentence
    }

    /// The session ended: whoever signs in next was told nothing.
    func drop() {
        told = nil
        asked = .no
    }

    /// "Retry" was tapped and "Connecting…" said for it.
    public func tapped() {
        told = (.connecting, nil)
        asked = .tapped
        taps += 1
    }
}

extension ConnectionSaid: CustomReflectable {
    /// A failure's sentence can carry the server's words.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
