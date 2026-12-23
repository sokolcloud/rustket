import Foundation
import RustketCore

@testable import RustketKit

final class FakeCandidate: CandidateCalls {
    private let shown: ServerCandidateInfo

    init(_ info: ServerCandidateInfo = Records.candidate()) {
        shown = info
    }

    func info() -> ServerCandidateInfo { shown }
}

/// "Add server" whose answers the test gives; each answer gets the number of its call, from 1.
/// Without an answer a probe finds a `FakeCandidate` and an add gives a `FakeAccount`.
final class FakeServers: AddServerCalls, @unchecked Sendable {
    typealias Probe = @Sendable (_ number: Int) async throws -> any CandidateCalls
    typealias Add = @Sendable (_ number: Int) async throws -> any AccountCalls

    private let lock = NSLock()
    private var urls: [String] = []
    private var given: [any CandidateCalls] = []
    private var probeAnswer: Probe?
    private var addAnswer: Add?

    /// The addresses probed, in order.
    var probed: [String] { lock.withLock { urls } }
    /// The addresses of the candidates added, in order.
    var added: [String] {
        let candidates = lock.withLock { given }
        return candidates.map { $0.info().url }
    }

    func onProbe(_ answer: @escaping Probe) { lock.withLock { probeAnswer = answer } }

    func onAdd(_ answer: @escaping Add) { lock.withLock { addAnswer = answer } }

    func probeServer(_ url: String) async throws -> any CandidateCalls {
        let (number, answer) = lock.withLock {
            urls.append(url)
            return (urls.count, probeAnswer)
        }
        return try await answer?(number) ?? FakeCandidate()
    }

    func addServer(_ candidate: any CandidateCalls) async throws -> any AccountCalls {
        let (number, answer) = lock.withLock {
            given.append(candidate)
            return (given.count, addAnswer)
        }
        return try await answer?(number) ?? FakeAccount()
    }
}
