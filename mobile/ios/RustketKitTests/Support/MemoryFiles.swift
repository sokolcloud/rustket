import Foundation

@testable import RustketKit

/// The file of one workspace in memory, which the test can hold at each point of a write, and refuse.
final class MemoryFiles: TextFiles, @unchecked Sendable {
    /// Before a write or a deletion touches the disk, before the texts it took are there, and after it.
    enum Place: CaseIterable { case before, bytes, after }

    private let lock = NSLock()
    private var file: KeptTexts?
    private var gate: (place: Place, gate: Gate)?
    private var isAtGate = false
    private var refuses = false
    private var written = 0
    private var deleted = 0

    var stored: KeptTexts? { lock.withLock { file } }
    /// How many were begun.
    var writes: Int { lock.withLock { written } }
    var deletions: Int { lock.withLock { deleted } }
    var isReached: Bool { lock.withLock { isAtGate } }

    func refuse(_ on: Bool) { lock.withLock { refuses = on } }

    /// In place of an earlier gate.
    func hold(_ place: Place) -> Gate {
        let new = Gate()
        lock.withLock { (gate, isAtGate) = ((place, new), false) }
        return new
    }

    func exists(_ server: String) async throws -> Bool { stored != nil }

    func read(_ server: String) async throws -> KeptTexts? { stored }

    func write(_ server: String, _ latest: LatestTexts) async throws -> LatestTexts.Value? {
        lock.withLock { written += 1 }
        await pass(.before)
        while let value = latest.value {
            await pass(.bytes)
            if lock.withLock({ refuses }) { throw CocoaError(.fileWriteOutOfSpace) }
            guard latest.allows(value) else { continue }
            let isEmpty = value.texts == KeptTexts(user: value.texts.user)
            lock.withLock { file = isEmpty ? nil : value.texts }
            await pass(.after)
            return value
        }
        return nil
    }

    func delete(_ server: String) async throws {
        lock.withLock { deleted += 1 }
        await pass(.before)
        try lock.withLock {
            if refuses { throw CocoaError(.fileWriteNoPermission) }
            file = nil
        }
    }

    func sweep(known: Set<String>) async throws {}

    private func pass(_ place: Place) async {
        let held: Gate? = lock.withLock {
            guard let gate, gate.place == place else { return nil }
            isAtGate = true
            return gate.gate
        }
        await held?.pass()
    }
}

extension MemoryFiles: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}
