import Foundation
import RustketCore

/// Turns the system's announcements of the default network into reports of a change. `initial` is
/// the default network when the announcements began (nil: there was none); the system then
/// announces it once, which is not a change. Another network, or the same one after a loss, is
/// reported online, the loss offline.
///
/// It decides under its lock and reports after letting it go, so the lock alone does not keep the
/// reports in order: callers call it from one serial queue.
public final class NetworkReporter<Network: Equatable & Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var current: Network?
    /// `current` is known.
    private var begun: Bool
    private let report: @Sendable (Bool) -> Void

    public init(initial: Network?, report: @escaping @Sendable (Bool) -> Void) {
        current = initial
        begun = true
        self.report = report
    }

    /// For a system that announces where it begins: the first `now(_:)` is not a change.
    public init(report: @escaping @Sendable (Bool) -> Void) {
        begun = false
        self.report = report
    }

    /// For a system that announces what is, not what comes and goes: the default network, nil for none.
    public func now(_ network: Network?) {
        let changed: Bool = lock.withLock {
            let changed = begun && current != network
            begun = true
            current = network
            return changed
        }
        if changed { report(network != nil) }
    }

    public func available(_ network: Network) { now(network) }

    /// The loss of a network that is not the current one is not a change.
    public func lost(_ network: Network) {
        let changed: Bool = lock.withLock {
            guard current == network else { return false }
            current = nil
            return true
        }
        if changed { report(false) }
    }
}

/// What Apple's path monitor announces, as the default network of a `NetworkReporter`.
public enum NetworkPath {
    /// The interfaces in the path's order, down to the first that is no tunnel: the network itself and
    /// a VPN over it. What stands below comes and goes (cellular data beside Wi-Fi) and is no change.
    /// Nil without a connection.
    public static func network(satisfied: Bool, interfaces: [(name: String, isTunnel: Bool)]) -> [String]? {
        guard satisfied else { return nil }
        let carrier = interfaces.firstIndex { !$0.isTunnel } ?? interfaces.endIndex
        return interfaces.prefix(carrier + 1).map(\.name)
    }
}

/// The way of the reports to the core, from any thread. It lets go of the core when the app closes,
/// whoever still holds the closure of a reporter.
final class NetworkLink: @unchecked Sendable {
    private let lock = NSLock()
    private var core: (any CoreCalls)?

    init(_ core: any CoreCalls) {
        self.core = core
    }

    func report(online: Bool) {
        let core = lock.withLock { self.core }
        core?.networkChanged(online: online)
    }

    func close() {
        // Let go outside the lock.
        let old = lock.withLock {
            defer { core = nil }
            return core
        }
        _ = old
    }
}
