import Foundation

/// The first of two words: what some work has made, or that its caller was cancelled and waits no more.
final class Answer<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<Value, any Error>?
    private var caller: CheckedContinuation<Value, any Error>?

    /// False: there was a word before this one, and nobody hears it.
    @discardableResult
    func give(_ new: Result<Value, any Error>) -> Bool {
        let (isFirst, waiting) = lock.withLock {
            guard result == nil else { return (false, nil as CheckedContinuation<Value, any Error>?) }
            result = new
            defer { caller = nil }
            return (true, caller)
        }
        waiting?.resume(with: new)
        return isFirst
    }

    /// For the work: whether anybody waits for it still.
    func check() throws {
        if isGiven { throw CancellationError() }
    }

    var isGiven: Bool { lock.withLock { result != nil } }

    /// Once. Throws `CancellationError` as soon as its task is cancelled, whatever the work does.
    func value() async throws -> Value {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { waiting in
                let early = lock.withLock {
                    if result == nil { caller = waiting }
                    return result
                }
                if let early { waiting.resume(with: early) }
            }
        } onCancel: {
            give(.failure(CancellationError()))
        }
    }
}
