import Foundation
import RustketCore

@testable import RustketKit

/// A whole core of the other fakes. The lifecycle calls are recorded by `life`, the answers of "add
/// server" given by `servers`; an added account joins the end of the core's order unless it is there.
final class FakeCore: CoreCalls, @unchecked Sendable {
    let life = FakeLife()
    let servers = FakeServers()
    private let lock = NSLock()
    private var known: [FakeAccount]
    private var broken: Set<String> = []
    private var pending: Bool
    private var language: AppLanguage = .system
    private var reports: [Bool] = []
    private var settingsReads = 0
    private var saves = 0
    private var termsGate: Gate?

    init(_ accounts: [FakeAccount] = [], pending: Bool = false) {
        known = accounts
        self.pending = pending
    }

    // What the test sees.

    var networkReports: [Bool] { lock.withLock { reports } }
    var settingsRead: Int { lock.withLock { settingsReads } }
    var termsSaves: Int { lock.withLock { saves } }

    // What the test sets.

    func set(_ accounts: [FakeAccount]) { lock.withLock { known = accounts } }

    func set(pending: Bool) { lock.withLock { self.pending = pending } }

    func holdTerms(at gate: Gate) { lock.withLock { termsGate = gate } }

    /// `account(id)` throws from now on.
    func breakAccount(_ id: String) { lock.withLock { _ = broken.insert(id) } }

    func set(_ language: AppLanguage) { lock.withLock { self.language = language } }

    // LifeCalls

    func beginSuspended() { life.beginSuspended() }

    func start() async throws -> [AccountInfo] {
        _ = try await life.start()
        return accounts()
    }

    func suspend() async throws { try await life.suspend() }

    func resume() { life.resume() }

    func secretsStatus() async throws -> SecretsStatus { try await life.secretsStatus() }

    // TermsCalls

    func termsPending() -> Bool { lock.withLock { pending } }

    func acceptTerms() async throws {
        let gate = lock.withLock {
            saves += 1
            return termsGate
        }
        await gate?.pass()
        lock.withLock { pending = false }
    }

    // AddServerCalls

    func probeServer(_ url: String) async throws -> any CandidateCalls { try await servers.probeServer(url) }

    func addServer(_ candidate: any CandidateCalls) async throws -> any AccountCalls {
        let account = try await servers.addServer(candidate)
        lock.withLock {
            if let added = account as? FakeAccount, !known.contains(where: { $0 === added }) { known.append(added) }
        }
        return account
    }

    // CoreCalls

    func appSettings() -> AppSettings {
        lock.withLock {
            settingsReads += 1
            return AppSettings(theme: .system, language: language, clock: .device, notifications: true)
        }
    }

    func accounts() -> [AccountInfo] { lock.withLock { known }.map { $0.info() } }

    func account(_ serverId: String) throws -> any AccountCalls {
        let found = lock.withLock { broken.contains(serverId) ? nil : known.first { $0.id == serverId } }
        guard let found else { throw FfiError.UnknownServer }
        return found
    }

    func networkChanged(online: Bool) { lock.withLock { reports.append(online) } }
}
