import Foundation
import RustketCore

/// The core's own lines at info and above. The core takes one sink for the life of the process.
final class CoreLog: LogSink, @unchecked Sendable {
    /// Nil where the app that runs the tests has set its own.
    static let shared: CoreLog? = {
        let log = CoreLog()
        return (try? setLogSink(sink: log, maxLevel: .info)) == nil ? nil : log
    }()

    private let lock = NSLock()
    private var written: [String] = []

    var lines: [String] { lock.withLock { written } }

    func log(level: LogLevel, target: String, message: String) throws {
        lock.withLock { written.append(message) }
    }

    /// The lines come from a thread of their own: waits until none has come for a moment. One that is later still
    /// is not looked at.
    func settled() async throws -> [String] {
        var count = -1
        while count != lines.count {
            count = lines.count
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        return lines
    }
}
