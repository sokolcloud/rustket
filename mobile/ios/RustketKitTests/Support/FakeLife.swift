import Foundation
import RustketCore

@testable import RustketKit

/// The lifecycle calls, recorded in their order. A test can hold the answer of `start` and
/// `suspend` and make the next one throw.
final class FakeLife: LifeCalls, @unchecked Sendable {
    enum Call: Hashable, Sendable { case start, suspend, secrets }

    /// Shows whether an object is still held.
    struct Weak<Object: AnyObject> { weak var object: Object? }

    /// Whether an awaited call has returned, seen without waiting for it.
    @MainActor
    final class Outcome<Value: Sendable> {
        private(set) var value: Value?

        init(_ call: @escaping @MainActor () async -> Value) {
            Task { value = await call() }
        }
    }

    private let accounts: [AccountInfo]
    private let lock = NSLock()
    private var recorded: [String] = []
    private var reads = 0
    private var gates: [Call: Gate] = [:]
    private var failures: [Call: any Error] = [:]
    private var backend = SecretsBackend.memory

    init(accounts: [AccountInfo] = []) {
        self.accounts = accounts
    }

    /// In order, without `secretsStatus`, which runs beside the others.
    var calls: [String] { lock.withLock { recorded } }

    var secretsReads: Int { lock.withLock { reads } }

    func set(_ backend: SecretsBackend) { lock.withLock { self.backend = backend } }

    /// From now on the call is recorded and then answers only once the gate is open.
    func hold(_ call: Call, at gate: Gate) { lock.withLock { gates[call] = gate } }

    /// The next answer of the call is this error, once.
    func failNext(_ call: Call, with error: any Error) { lock.withLock { failures[call] = error } }

    func beginSuspended() { record("beginSuspended") }

    func start() async throws -> [AccountInfo] {
        record("start")
        try await answer(.start)
        return accounts
    }

    func suspend() async throws {
        record("suspend")
        try await answer(.suspend)
    }

    func resume() { record("resume") }

    func secretsStatus() async throws -> SecretsStatus {
        lock.withLock { reads += 1 }
        try await answer(.secrets)
        return SecretsStatus(backend: lock.withLock { backend })
    }

    /// Waits for the call with a timeout: one that never returns fails the test, not hangs it.
    @MainActor
    static func returns(
        _ what: String, timeout: TimeInterval = 10, _ call: @escaping @MainActor () async -> Void
    ) async throws {
        let outcome = Outcome(call)
        try await waitUntil(what, timeout: timeout) { outcome.value != nil }
    }

    private func record(_ call: String) { lock.withLock { recorded.append(call) } }

    private func answer(_ call: Call) async throws {
        await lock.withLock { gates[call] }?.pass()
        if let error = lock.withLock({ failures.removeValue(forKey: call) }) { throw error }
    }
}
