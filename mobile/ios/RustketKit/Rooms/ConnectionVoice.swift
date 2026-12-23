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

/// What a person was told of one account's connection. A state is offered to `next` once it held for
/// `wait`.
@MainActor
@Observable
public final class ConnectionSaid {
    /// While it stays equal the wait goes on: other states of a busy account do not start it again.
    public struct Key: Equatable, Sendable, Unprinted {
        public let kind: ConnectionKind
        public let sentence: LocalizedText?
        public let delay: Duration
        public let taps: Int
    }

    /// The taps on "Retry": the state after one is judged again, also when it never changed.
    private var taps = 0
    /// The last thing said that is not over; nil: connected, as far as the person knows.
    @ObservationIgnored private var told: (kind: ConnectionKind, sentence: LocalizedText?)?
    /// "Retry" was tapped and its outcome not judged yet.
    @ObservationIgnored private var asked = false

    init() {}

    public func key(_ state: AccountSnapshot) -> Key {
        let kind = ConnectionKind.of(state)
        // "Connected" is true at once, also while saved data is still on screen.
        let delay = kind == .online ? .zero : ListRules.stripDelay(state)
        return Key(kind: kind, sentence: kind.sentence(state), delay: delay, taps: taps)
    }

    /// As long as the strip waits, and after a tap time for its try.
    public func wait(_ key: Key) -> Duration {
        asked && key.kind != .online ? max(key.delay, ListRules.quiet) : key.delay
    }

    /// The sentence to say; nil: nothing is said.
    public func next(_ key: Key) -> LocalizedText? {
        // What was said still stands when the app comes back.
        if key.kind == .quiet { return nil }
        asked = false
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
        asked = false
    }

    /// "Retry" was tapped and "Connecting…" said for it.
    public func tapped() {
        told = (.connecting, nil)
        asked = true
        taps += 1
    }
}

extension ConnectionSaid: CustomReflectable {
    /// A failure's sentence can carry the server's words.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
