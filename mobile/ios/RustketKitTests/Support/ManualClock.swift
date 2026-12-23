import Foundation

@testable import RustketKit

/// A clock that stands still until the test moves it.
final class ManualClock: @unchecked Sendable {
    typealias Time = ContinuousClock.Instant

    private struct Waiter {
        let until: Time
        let continuation: CheckedContinuation<Void, any Error>
    }

    private let lock = NSLock()
    private var time = ContinuousClock.now
    private var waiters: [UUID: Waiter] = [:]

    var now: Time { lock.withLock { time } }

    /// How long those who wait still have to.
    var waits: [Duration] { lock.withLock { waiters.values.map { time.duration(to: $0.until) }.sorted() } }

    var model: ModelClock {
        ModelClock(now: { self.now }, wait: { try await self.wait(until: $0) })
    }

    func advance(by duration: Duration) {
        let ready = lock.withLock {
            time += duration
            let ready = waiters.filter { $0.value.until <= time }
            for id in ready.keys { waiters[id] = nil }
            return ready.values.map(\.continuation)
        }
        for continuation in ready { continuation.resume() }
    }

    private func wait(until: Time) async throws {
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                let isOver = lock.withLock {
                    guard !Task.isCancelled, until > time else { return true }
                    waiters[id] = Waiter(until: until, continuation: continuation)
                    return false
                }
                if isOver { continuation.resume() }
            }
            try Task.checkCancellation()
        } onCancel: {
            lock.withLock { waiters.removeValue(forKey: id) }?.continuation.resume(throwing: CancellationError())
        }
    }
}
