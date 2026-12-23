import Observation

/// The terms screen: `pending` while the terms are to be accepted, `saving` while an acceptance is
/// being saved, `failed` after it was not.
public struct TermsState: Equatable, Sendable {
    public var pending: Bool
    public var saving = false
    public var failed = false
}

/// Reads from the facade whether the terms are pending when it is made (before the first decision
/// about resuming), once the core has started and after an acceptance.
@MainActor
@Observable
public final class TermsModel {
    public private(set) var state: TermsState

    /// Nil once closed: the core ends with its last reference, and the app model keeps this object.
    @ObservationIgnored private var calls: (any TermsCalls)?
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let untilStarted: @MainActor () async -> Bool
    @ObservationIgnored private let accepted: @MainActor () -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void

    /// `untilStarted` waits for the core's start (the facade records nothing before it) and is
    /// false when there will be none; `accepted` runs once the state says that nothing is pending.
    /// The closures are kept after `close()`, so they must not hold the core.
    init(
        calls: any TermsCalls, tracker: CallTracker, untilStarted: @escaping @MainActor () async -> Bool,
        accepted: @escaping @MainActor () -> Void, log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.tracker = tracker
        self.untilStarted = untilStarted
        self.accepted = accepted
        self.log = log
        state = TermsState(pending: calls.termsPending())
    }

    /// A tap on "I agree"; saves once at a time.
    public func accept() {
        guard calls != nil, state.pending, !state.saving else { return }
        state = TermsState(pending: true, saving: true)
        Task { await save() }
    }

    /// Once the core has started: the facade says "pending" also when it cannot open its config, as
    /// before the first unlock after a restart of the device.
    func readAgain() {
        guard let calls, state.pending, !state.saving, !calls.termsPending() else { return }
        state = TermsState(pending: false)
    }

    /// A save under way runs to its end; its answer changes nothing any more.
    func close() {
        calls = nil
    }

    private func save() async {
        let started = await untilStarted()
        guard let calls else { return }
        var saved = false
        if started {
            do {
                try await tracker.run { try await calls.acceptTerms() }
                saved = true
            } catch {
                log("terms not accepted: \(ErrorName.of(error))")
            }
        }
        guard self.calls != nil else { return }
        let pending = !saved || calls.termsPending()
        state = TermsState(pending: pending, failed: pending)
        if !pending { accepted() }
    }
}
