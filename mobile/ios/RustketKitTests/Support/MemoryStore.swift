import Foundation
import RustketCore

/// The host's secret store in memory: it outlives the cores of a test, as a keychain does. Called
/// on Rust's thread `rustket-keyring`.
final class MemoryStore: HostSecretStore, @unchecked Sendable {
    private struct Key: Hashable {
        let service: String
        let account: String

        /// The core's own trial of the store.
        var isProbe: Bool { service.contains(":probe") || account.contains(":probe") }
    }

    private let lock = NSCondition()
    private var entries: [Key: Data] = [:]
    private var readsHeld = false
    private var readsFail = false

    var hasToken: Bool { locked { entries.keys.contains { !$0.isProbe } } }

    /// What the core keeps secret on this device now.
    var secrets: [String] {
        locked { entries.filter { !$0.key.isProbe }.map { String(decoding: $0.value, as: UTF8.self) } }
    }

    /// From now on a read of anything but the trial waits for `releaseReads()`.
    func holdReads() { locked { readsHeld = true } }

    /// From now on a read of anything but the trial throws, as a keychain's does before the first unlock.
    func failReads() { locked { readsFail = true } }

    /// The keychain keeps nothing of what was in it.
    func loseAll() { locked { entries = [:] } }

    /// Reads work again.
    func releaseReads() {
        locked {
            readsFail = false
            readsHeld = false
            lock.broadcast()
        }
    }

    func get(service: String, account: String) throws -> Data? {
        let key = Key(service: service, account: account)
        return try locked {
            while readsHeld, !key.isProbe {
                lock.wait()
            }
            if readsFail, !key.isProbe { throw HostSecretStoreError.Unavailable(reason: "locked") }
            return entries[key]
        }
    }

    func set(service: String, account: String, value: Data) throws {
        locked { entries[Key(service: service, account: account)] = value }
    }

    func delete(service: String, account: String) throws -> Bool {
        locked { entries.removeValue(forKey: Key(service: service, account: account)) != nil }
    }

    private func locked<T>(_ work: () throws -> T) rethrows -> T {
        lock.lock()
        defer { lock.unlock() }
        return try work()
    }
}
