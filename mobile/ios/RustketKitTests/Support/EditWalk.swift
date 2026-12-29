import Foundation
import RustketCore

/// The end of the next save, and the ends of the texts that are asked for.
final class WalkAnswers: @unchecked Sendable {
    private let lock = NSLock()
    private var next: (gate: Gate, error: FfiError?)?
    private var texts: [String: String] = [:]

    func set(_ gate: Gate, _ error: FfiError?) { lock.withLock { next = (gate, error) } }
    func set(_ texts: [String: String]) { lock.withLock { self.texts = texts } }
    func text(_ id: String) -> String { lock.withLock { texts[id] ?? "" } }

    func pass() async throws {
        guard let next = lock.withLock({ next }) else { return }
        await next.gate.pass()
        if let error = next.error { throw error }
    }
}

/// SplitMix64: the same numbers for the same seed.
struct WalkDice: RandomNumberGenerator {
    private var state: UInt64

    init(_ seed: UInt64) { state = seed &* 7919 }

    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

struct WrongWalk: Error, CustomStringConvertible {
    let description: String
}
