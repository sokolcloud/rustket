import RustketCore

/// Gives the core what is typed into the search: once the typing pauses, an empty text at once. One at a
/// time, in the order they were due.
@MainActor
final class FilterSender {
    static let pause = Duration.milliseconds(300)

    private let tracker: CallTracker
    private let clock: ModelClock
    /// Nil once closed: the core ends only with its last reference.
    private var calls: (any AccountCalls)?
    private var typing: Task<Void, Never>?
    private var due: [String] = []
    private var isSending = false

    init(calls: any AccountCalls, tracker: CallTracker, clock: ModelClock) {
        self.calls = calls
        self.tracker = tracker
        self.clock = clock
    }

    /// Whatever still waits for its pause falls away.
    func send(_ filter: String) {
        typing?.cancel()
        typing = nil
        guard calls != nil else { return }
        guard !filter.isEmpty else { return emit(filter) }
        let until = clock.now() + Self.pause
        typing = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard !Task.isCancelled else { return }
            self?.typing = nil
            self?.emit(filter)
        }
    }

    func close() {
        calls = nil
        typing?.cancel()
        typing = nil
        due = []
    }

    private func emit(_ filter: String) {
        due.append(filter)
        guard !isSending else { return }
        isSending = true
        Task {
            while let calls, !due.isEmpty {
                let filter = due.removeFirst()
                try? await tracker.run { calls.setRoomFilter(filter) }
            }
            isSending = false
        }
    }
}

extension FilterSender: CustomReflectable {
    /// `dump` would print what was typed.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
