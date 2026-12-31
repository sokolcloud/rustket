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
    private var isRefused: (String) -> Bool = { _ in false }
    private var broken: Set<String> = []
    private var hasStarts = true
    private var looked = 0
    private var wholeGate: Gate?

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

    /// The disk takes no copy of such a name.
    func refuses(_ names: @escaping (String) -> Bool) { lock.withLock { isRefused = names } }

    /// Nor does a film play.
    func breaksPDF(_ path: String) { lock.withLock { _ = broken.insert(path) } }

    /// Each file goes just before it is read.
    func losesStarts() { lock.withLock { hasStarts = false } }

    /// How often a whole file was read.
    var looks: Int { lock.withLock { looked } }

    func holdWhole() -> Gate {
        let gate = Gate()
        lock.withLock { wholeGate = gate }
        return gate
    }

    func isThere(_ path: String) -> Bool { self[path] != nil }

    func start(of path: String, _ count: Int) async -> Data? {
        lock.withLock { hasStarts } ? self[path].map { Data($0.prefix(count)) } : nil
    }

    func whole(_ path: String) async -> Data? {
        let gate = lock.withLock {
            looked += 1
            return wholeGate
        }
        await gate?.pass()
        return self[path]
    }

    func isReadablePDF(_ path: String) async -> Bool { lock.withLock { !broken.contains(path) } }

    func isFilm(_ file: LocalFile) async -> Bool { lock.withLock { !broken.contains(file.path) } }

    func copy(_ path: String, as name: String) async throws -> URL {
        await lock.withLock { gate }?.pass()
        if let error = lock.withLock({ refusal }) { throw error }
        if lock.withLock({ isRefused(name) }) { throw FfiError.Storage(failure: .other) }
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
