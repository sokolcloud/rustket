import Foundation
import Observation
import RustketCore

public enum AddServerPhase: Equatable, Sendable {
    /// The address field; `adding`: the error came from the add, not from the probe.
    case edit(error: LocalizedText?, adding: Bool)
    case probing
    /// The probed server, shown before it is added.
    case found(info: ServerCandidateInfo, adding: Bool)
}

/// The "add server" screen: the address, the probe and the candidate it found.
@MainActor
@Observable
public final class AddServerModel {
    /// Only in memory, never in a log: it may carry a password.
    public private(set) var address = ""
    public private(set) var phase = AddServerPhase.edit(error: nil, adding: false)
    /// The address came from a link; above the field until the screen is left.
    public private(set) var linkNotice: LocalizedText?

    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let added: @MainActor (any AccountCalls) -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any AddServerCalls)?
    @ObservationIgnored private var candidate: (any CandidateCalls)?
    /// Of the probe whose answer counts: a probe cannot be stopped.
    @ObservationIgnored private var probeNumber = 0

    init(
        calls: any AddServerCalls, tracker: CallTracker, added: @escaping @MainActor (any AccountCalls) -> Void,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.tracker = tracker
        self.added = added
        self.log = log
    }

    /// The field stays on screen while the address is probed: what is typed then is not taken.
    public func setAddress(_ value: String) {
        guard calls != nil, case .edit = phase else { return }
        address = value
        phase = .edit(error: nil, adding: false)
    }

    public func probe() {
        let url = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard calls != nil, !url.isEmpty, case .edit = phase else { return }
        probeNumber += 1
        phase = .probing
        let number = probeNumber
        Task { await runProbe(url, number: number) }
    }

    public func add() {
        guard calls != nil, let candidate, case .found(let info, adding: false) = phase else { return }
        phase = .found(info: info, adding: true)
        Task { await runAdd(candidate) }
    }

    /// Back from the probe or the found server to the address; false when already there.
    @discardableResult
    public func back() -> Bool {
        guard calls != nil else { return false }
        if case .edit = phase { return false }
        if !addUnderWay { reset() }
        return true
    }

    /// The screen is left, or opened anew. An add under way goes on: one that is refused after the
    /// screen was left keeps its address and its error until the next opening.
    public func clear() {
        guard calls != nil, !addUnderWay else { return }
        reset()
        address = ""
        linkNotice = nil
    }

    /// A link's address in the field; it is never probed by itself. False: an add is under way, and
    /// nothing changed.
    func prefill(_ address: String) -> Bool {
        guard calls != nil, !addUnderWay else { return false }
        reset()
        self.address = address
        linkNotice = L10n.mobile_add_server_link_notice(server: address)
        return true
    }

    func close() {
        calls = nil
        linkNotice = nil
        candidate = nil
        address = ""
    }

    /// The server is being written to the config: let it finish.
    private var addUnderWay: Bool {
        if case .found(_, adding: true) = phase { return true }
        return false
    }

    private func reset() {
        probeNumber += 1
        candidate = nil
        phase = .edit(error: nil, adding: false)
    }

    // The tasks look at `calls` again when they start: `close()` may have come before, and the
    // tracker does not count a call that has not begun.

    private func runProbe(_ url: String, number: Int) async {
        guard let calls, number == probeNumber else { return }
        do {
            let found = try await tracker.run { try await calls.probeServer(url) }
            guard self.calls != nil, number == probeNumber else { return }
            candidate = found
            phase = .found(info: found.info(), adding: false)
        } catch {
            log("probe failed: \(ErrorName.of(error))")
            guard self.calls != nil, number == probeNumber else { return }
            phase = .edit(error: Sentences.told(error), adding: false)
        }
    }

    private func runAdd(_ candidate: any CandidateCalls) async {
        guard let calls else { return }
        do {
            let account = try await tracker.run { try await calls.addServer(candidate) }
            guard self.calls != nil else { return }
            address = ""
            linkNotice = nil
            reset()
            added(account)
        } catch {
            log("add failed: \(ErrorName.of(error))")
            guard self.calls != nil else { return }
            self.candidate = nil
            phase = .edit(error: Sentences.told(error), adding: true)
        }
    }
}

extension AddServerModel: CustomReflectable {
    /// `dump` would print the address, which may carry a password.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
