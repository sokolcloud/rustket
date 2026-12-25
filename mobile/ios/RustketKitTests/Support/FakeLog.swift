import Foundation

/// The lines a model logs, from any thread.
final class FakeLog: @unchecked Sendable {
    private let lock = NSLock()
    private var written: [String] = []

    var lines: [String] { lock.withLock { written } }

    func write(_ line: String) { lock.withLock { written.append(line) } }

    /// The lines so far, which are gone from it then.
    func taken() -> [String] {
        lock.withLock {
            defer { written = [] }
            return written
        }
    }
}

/// What a panic of the core looks like to a caller: an error that is no `FfiError`.
struct NoFfiError: Error {}
