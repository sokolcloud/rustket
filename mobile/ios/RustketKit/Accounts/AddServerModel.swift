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
    /// Only in memory, never in a log: it may carry a password. Half typed it waits for whoever was taken away.
    public private(set) var address = ""
    public private(set) var phase = AddServerPhase.edit(error: nil, adding: false)
    /// The address came from a link; above the field for as long as that address waits there.
    public private(set) var linkNotice: LocalizedText?

    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let added: @MainActor (any AccountCalls) -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any AddServerCalls)?
    @ObservationIgnored private var candidate: (any CandidateCalls)?
    /// Of the probe whose answer counts: a probe cannot be stopped.
    @ObservationIgnored private var probeNumber = 0
    /// The person has closed the screen while the server was being added.
    @ObservationIgnored private var isGivenUp = false
    /// The screen was left and has not come again. Without a workspace it shows by itself, so it is not left at first.
    @ObservationIgnored private var isLeft = false

    init(
        calls: any AddServerCalls, tracker: CallTracker, added: @escaping @MainActor (any AccountCalls) -> Void,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.tracker = tracker
        self.added = added
        self.log = log
    }

    /// The field stays on screen while the address is probed: what is typed then is not taken. Nor is what it still
    /// writes while its screen goes.
    public func setAddress(_ value: String) {
        guard calls != nil, !isLeft, case .edit = phase else { return }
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

    /// The person has closed the screen. An add under way goes on: one that is refused after that keeps its address
    /// and its error until the next opening.
    public func clear() {
        guard calls != nil else { return }
        isLeft = true
        isGivenUp = addUnderWay
        guard !addUnderWay else { return }
        reset()
        address = ""
        linkNotice = nil
    }

    /// Something else has taken the screen: the address waits for the person. One that can hold a secret does not.
    func leaves() {
        guard calls != nil else { return }
        isLeft = true
        guard !addUnderWay else { return }
        guard Self.isPlain(address) else { return clear() }
        reset()
    }

    /// The screen comes. An add under way shows again.
    func opens() {
        guard calls != nil else { return }
        defer { isLeft = false }
        if isGivenUp, !addUnderWay { return clear() }
        isGivenUp = false
        leaves()
    }

    /// Whether it has the shape of a server's address, also while it is half typed: scheme, host, port and path, and no
    /// sign that none of them has. "leo:12345" cannot be told from a host with its port, nor a token in the path from a
    /// folder of the server.
    static func isPlain(_ address: String) -> Bool {
        let address = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let scheme = ["http://", "https://"].first { address.lowercased().hasPrefix($0) }
        var rest = address.dropFirst(scheme?.count ?? 0)
        guard !rest.isEmpty else { return true }
        if rest.first == "[" {
            let inner = rest.dropFirst().prefix { $0.isASCII && $0.isHexDigit || $0 == ":" || $0 == "." }
            rest = rest.dropFirst(1 + inner.count)
            guard !rest.isEmpty else { return true }
            guard rest.removeFirst() == "]" else { return false }
        } else {
            let host = rest.prefix { isWord($0) || $0 == "." || $0 == "-" || $0 == "_" }
            guard !host.isEmpty else { return false }
            rest = rest.dropFirst(host.count)
        }
        if rest.first == ":" {
            let port = rest.dropFirst().prefix(5).prefix(while: isDigit)
            rest = rest.dropFirst(1 + port.count)
        }
        return rest.isEmpty || rest.first == "/" && rest.allSatisfy { isWord($0) || "/.-_~".contains($0) }
    }

    private static func isDigit(_ sign: Character) -> Bool { sign.isASCII && sign.isNumber }

    /// A letter of any script, or a digit.
    private static func isWord(_ sign: Character) -> Bool { sign.isLetter || isDigit(sign) }

    /// A link's address in the field; it is never probed by itself. False: an add is under way, and
    /// nothing changed.
    func prefill(_ address: String) -> Bool {
        guard calls != nil, !addUnderWay else { return false }
        reset()
        self.address = address
        linkNotice = L10n.mobile_add_server_link_notice(server: address)
        (isGivenUp, isLeft) = (false, false)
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
