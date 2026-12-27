import Foundation

@testable import RustketKit

/// The real files of the texts, which the test can hold, refuse and look into.
final class HeldFiles: TextFiles, @unchecked Sendable {
    let folder: URL
    private let real: TextFolder
    private let lock = NSLock()
    private var gates: [Call: Gate] = [:]
    private var refusal: (any Error)?
    private var isDead = false
    private var made: [Call] = []

    /// `wrote`: the bytes of a write are there, and nobody knows it yet; only for `hold`.
    enum Call { case look, read, write, wrote, delete, sweep }

    init(_ folder: URL) {
        self.folder = folder
        real = TextFolder(folder)
    }

    /// What was begun, in order.
    var calls: [Call] { lock.withLock { made } }

    func count(_ call: Call) -> Int { calls.filter { $0 == call }.count }

    /// From now on these wait before they touch the disk.
    func hold(_ call: Call) -> Gate {
        let gate = Gate()
        lock.withLock { gates[call] = gate }
        return gate
    }

    /// Nil: they work again.
    func refuseWrites(_ error: (any Error)?) { lock.withLock { refusal = error } }

    /// The rights of the folder: with `false` nothing in it can be deleted or written.
    func opens(_ on: Bool) throws {
        try FileManager.default.setAttributes([.posixPermissions: on ? 0o700 : 0o500], ofItemAtPath: folder.path)
    }

    /// The process has ended here, whatever its models still do: the disk stays as it is.
    func die() { lock.withLock { isDead = true } }

    /// The bytes of all files, also of one that is hidden or half written.
    var bytes: Data {
        let names = (try? FileManager.default.subpathsOfDirectory(atPath: folder.path)) ?? []
        return names.sorted().compactMap { try? Data(contentsOf: folder.appendingPathComponent($0)) }
            .reduce(Data(), +)
    }

    var names: [String] { ((try? FileManager.default.subpathsOfDirectory(atPath: folder.path)) ?? []).sorted() }

    func holds(_ text: String) -> Bool { bytes.range(of: Data(text.utf8)) != nil }

    /// The same once the new file is in its place: until then a write may still be given up.
    func isWritten(_ text: String) -> Bool { !names.contains { $0.hasSuffix(".new") } && holds(text) }

    func file(_ name: String) -> URL { folder.appendingPathComponent(name) }

    func exists(_ server: String) async throws -> Bool { try await pass(.look) ? real.exists(server) : false }

    func read(_ server: String) async throws -> KeptTexts? {
        try await pass(.read) ? real.read(server) : nil
    }

    func write(_ server: String, _ latest: LatestTexts) async throws -> LatestTexts.Value? {
        guard await pass(.write) else { return nil }
        if let error = lock.withLock({ refusal }) { throw error }
        let value = try await real.write(server, latest)
        await lock.withLock { gates[.wrote] }?.pass()
        return value
    }

    func delete(_ server: String) async throws { if await pass(.delete) { try await real.delete(server) } }

    func sweep(known: Set<String>) async throws {
        if await pass(.sweep) { try await real.sweep(known: known) }
    }

    /// False: the process has ended.
    private func pass(_ call: Call) async -> Bool {
        let gate = lock.withLock {
            made.append(call)
            return gates[call]
        }
        await gate?.pass()
        return lock.withLock { !isDead }
    }
}

extension HeldFiles: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}
