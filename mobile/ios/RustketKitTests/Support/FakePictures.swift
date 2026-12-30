import Foundation
import RustketCore

@testable import RustketKit

/// Answers for the pictures' addresses, from any thread. Without an answer a picture is "<server> <address>".
final class FakePictures: @unchecked Sendable {
    private let lock = NSLock()
    private var questions: [String] = []
    private var running = 0
    private var greatest = 0
    private var gates: [String: Gate] = [:]
    private var errors: [String: any Error] = [:]
    private var answers: [String: Asset] = [:]

    var asked: [String] { lock.withLock { questions } }
    var inside: Int { lock.withLock { running } }
    var most: Int { lock.withLock { greatest } }

    func hold(_ address: String) { lock.withLock { gates[address] = Gate() } }

    func gate(_ address: String) -> Gate? { lock.withLock { gates[address] } }

    func open(_ address: String) { lock.withLock { gates.removeValue(forKey: address) }?.open() }

    func openAll() {
        let all = lock.withLock {
            defer { gates = [:] }
            return gates.values
        }
        for gate in all { gate.open() }
    }

    func fail(_ address: String, _ error: (any Error)?) { lock.withLock { errors[address] = error } }

    func answer(_ address: String, _ asset: Asset) { lock.withLock { answers[address] = asset } }

    /// The answer is the one of when it was asked.
    func fetch(_ server: String, _ address: String) async throws -> Asset {
        let (gate, error, answer) = lock.withLock {
            questions.append("\(server) \(address)")
            running += 1
            greatest = max(greatest, running)
            return (gates[address], errors[address], answers[address])
        }
        defer { lock.withLock { running -= 1 } }
        await gate?.pass()
        if let error { throw error }
        return answer ?? Records.asset("\(server) \(address)")
    }
}
