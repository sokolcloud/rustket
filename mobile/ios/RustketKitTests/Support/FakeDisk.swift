import Foundation
import RustketCore

@testable import RustketKit

/// The files that the core has written, by their paths, and the copies of them.
final class FakeDisk: FileDisk, @unchecked Sendable {
    private let lock = NSLock()
    private var files: [String: Data] = [:]
    private var made: [URL] = []
    private var left: [URL] = []
    private var sweeps = 0
    private var gate: Gate?
    private var refusal: FfiError?

    subscript(path: String) -> Data? {
        get { lock.withLock { files[path] } }
        set { lock.withLock { files[path] = newValue } }
    }

    /// The names of all copies made, in order, and those that are there still.
    var names: [String] { lock.withLock { made.map(\.lastPathComponent) } }
    var copies: [URL] { lock.withLock { left } }
    var swept: Int { lock.withLock { sweeps } }

    /// A copy waits here before it is made.
    func holdCopies() -> Gate {
        let gate = Gate()
        lock.withLock { self.gate = gate }
        return gate
    }

    func refuseCopies(_ error: FfiError) { lock.withLock { refusal = error } }

    func isThere(_ path: String) -> Bool { self[path] != nil }

    func start(of path: String, _ count: Int) async -> Data? { self[path].map { Data($0.prefix(count)) } }

    func copy(_ path: String, as name: String) async throws -> URL {
        await lock.withLock { gate }?.pass()
        if let error = lock.withLock({ refusal }) { throw error }
        let copy = URL(fileURLWithPath: "/shared/\(UUID().uuidString)/\(name)")
        lock.withLock {
            made.append(copy)
            left.append(copy)
        }
        return copy
    }

    func remove(_ copy: URL) async { lock.withLock { left.removeAll { $0 == copy } } }

    func sweep() async throws {
        lock.withLock {
            sweeps += 1
            left = []
        }
    }
}
