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

    var hasToken: Bool { locked { entries.keys.contains { !$0.isProbe } } }

    /// From now on a read of anything but the trial waits for `releaseReads()`.
    func holdReads() { locked { readsHeld = true } }

    func releaseReads() {
        locked {
            readsHeld = false
            lock.broadcast()
        }
    }

    func get(service: String, account: String) throws -> Data? {
        let key = Key(service: service, account: account)
        return locked {
            while readsHeld, !key.isProbe {
                lock.wait()
            }
            return entries[key]
        }
    }

    func set(service: String, account: String, value: Data) throws {
        locked { entries[Key(service: service, account: account)] = value }
    }

    func delete(service: String, account: String) throws -> Bool {
        locked { entries.removeValue(forKey: Key(service: service, account: account)) != nil }
    }

    private func locked<T>(_ work: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return work()
    }
}
