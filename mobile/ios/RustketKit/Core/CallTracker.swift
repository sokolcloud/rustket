/// Counts the facade's calls under way. Swift cannot stop them and each keeps the core alive, so
/// `AppModel.close()` waits for them here.
@MainActor
final class CallTracker {
    private(set) var running = 0
    private var waiting: [CheckedContinuation<Void, Never>] = []

    /// Makes the call off the main actor and counts it until it has returned.
    func run<T: Sendable>(_ call: @Sendable () async throws -> T) async throws -> T {
        running += 1
        defer { ended() }
        return try await call()
    }

    /// Returns once no call is under way.
    func idle() async {
        while running > 0 {
            await withCheckedContinuation { waiting.append($0) }
        }
    }

    private func ended() {
        running -= 1
        guard running == 0 else { return }
        let ready = waiting
        waiting = []
        for continuation in ready {
            continuation.resume()
        }
    }
}
