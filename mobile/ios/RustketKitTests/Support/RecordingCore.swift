import Foundation
import RustketCore

@testable import RustketKit

/// A real core whose lifecycle calls are recorded, then made, and whose refusals are kept as the
/// models got them. It can refuse to save the acceptance of the terms.
final class RecordingCore: CoreCalls, @unchecked Sendable {
    private let real: any CoreCalls
    private let lock = NSLock()
    private var recorded: [String] = []
    private var thrown: [any Error] = []
    private var refusal: (any Error)?

    init(_ real: any CoreCalls) {
        self.real = real
    }

    /// "beginSuspended", "start", "suspend", "resume", in order.
    var calls: [String] { lock.withLock { recorded } }

    func count(_ call: String) -> Int { calls.filter { $0 == call }.count }

    /// What the probes, the adds, the removals, the links and the calls of the sign-ins threw, in order.
    var errors: [any Error] { lock.withLock { thrown } }

    /// Until it is nil `acceptTerms` throws this and saves nothing.
    func refuseTerms(with error: (any Error)?) { lock.withLock { refusal = error } }

    func beginSuspended() {
        record("beginSuspended")
        real.beginSuspended()
    }

    func start() async throws -> [AccountInfo] {
        record("start")
        return try await real.start()
    }

    func suspend() async throws {
        record("suspend")
        try await real.suspend()
    }

    func resume() {
        record("resume")
        real.resume()
    }

    func secretsStatus() async throws -> SecretsStatus {
        try await real.secretsStatus()
    }

    func termsPending() -> Bool { real.termsPending() }

    func acceptTerms() async throws {
        if let error = lock.withLock({ refusal }) { throw error }
        try await real.acceptTerms()
    }

    func probeServer(_ url: String) async throws -> any CandidateCalls {
        try await keepingErrors { try await real.probeServer(url) }
    }

    func addServer(_ candidate: any CandidateCalls) async throws -> any AccountCalls {
        try await keepingErrors { RecordingAccount(try await real.addServer(candidate), keep: { self.keep($0) }) }
    }

    func appSettings() -> AppSettings { real.appSettings() }

    func accounts() -> [AccountInfo] { real.accounts() }

    func account(_ serverId: String) throws -> any AccountCalls {
        RecordingAccount(try real.account(serverId), keep: { self.keep($0) })
    }

    func handleUrl(_ url: String) async throws -> LinkOutcome {
        try await keepingErrors { try await real.handleUrl(url) }
    }

    func removeServer(_ serverId: String) async throws {
        try await keepingErrors { try await real.removeServer(serverId) }
    }

    func networkChanged(online: Bool) { real.networkChanged(online: online) }

    private func record(_ call: String) { lock.withLock { recorded.append(call) } }

    private func keep(_ error: any Error) { lock.withLock { thrown.append(error) } }

    private func keepingErrors<T>(_ call: () async throws -> T) async throws -> T {
        do {
            return try await call()
        } catch {
            keep(error)
            throw error
        }
    }
}

/// A real account that gives the errors of its sign-ins to `keep`.
private final class RecordingAccount: AccountCalls {
    private let real: any AccountCalls
    private let keep: @Sendable (any Error) -> Void

    init(_ real: any AccountCalls, keep: @escaping @Sendable (any Error) -> Void) {
        self.real = real
        self.keep = keep
    }

    func serverId() -> String { real.serverId() }

    func info() -> AccountInfo { real.info() }

    func state() -> AccountSnapshot { real.state() }

    func roomList() -> RoomListSnapshot { real.roomList() }

    func setObserver(_ observer: (any AccountObserver)?) { real.setObserver(observer) }

    func loginPassword(user: String, password: String) async throws -> LoginOutcome {
        try await keepingErrors { try await real.loginPassword(user: user, password: password) }
    }

    func submitTwoFactorCode(_ code: String) async throws -> LoginOutcome {
        try await keepingErrors { try await real.submitTwoFactorCode(code) }
    }

    func resendEmailCode() async throws { try await keepingErrors { try await real.resendEmailCode() } }

    func cancelLogin() { real.cancelLogin() }

    func beginBrowserLogin(service: String?) async throws -> BrowserLoginRequest {
        try await keepingErrors { try await real.beginBrowserLogin(service: service) }
    }

    func confirmAccount(id: UInt64, accept: Bool) async throws -> LoginOutcome {
        try await keepingErrors { try await real.confirmAccount(id: id, accept: accept) }
    }

    func encryptionPendingPassphrase() async throws -> Bool { try await real.encryptionPendingPassphrase() }

    func reloadLoginOptions() async throws -> LoginOptions { try await real.reloadLoginOptions() }

    func logout(everywhere: Bool) async throws { try await real.logout(everywhere: everywhere) }

    func reconnect() { real.reconnect() }

    private func keepingErrors<T>(_ call: () async throws -> T) async throws -> T {
        do {
            return try await call()
        } catch {
            keep(error)
            throw error
        }
    }
}
