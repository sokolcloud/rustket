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
    private var seenLists: [RoomListSnapshot] = []

    init(_ real: any CoreCalls) {
        self.real = real
    }

    /// "beginSuspended", "start", "suspend", "resume", in order.
    var calls: [String] { lock.withLock { recorded } }

    func count(_ call: String) -> Int { calls.filter { $0 == call }.count }

    /// What the probes, the adds, the removals, the links and the calls of the sign-ins threw, in order.
    var errors: [any Error] { lock.withLock { thrown } }

    /// Every list that an account's observer got, in order: the stream after it keeps only the newest.
    var lists: [RoomListSnapshot] { lock.withLock { seenLists } }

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
        try await keepingErrors { recording(try await real.addServer(candidate)) }
    }

    func appSettings() -> AppSettings { real.appSettings() }

    func accounts() -> [AccountInfo] { real.accounts() }

    func account(_ serverId: String) throws -> any AccountCalls {
        recording(try real.account(serverId))
    }

    func handleUrl(_ url: String) async throws -> LinkOutcome {
        try await keepingErrors { try await real.handleUrl(url) }
    }

    func removeServer(_ serverId: String) async throws {
        try await keepingErrors { try await real.removeServer(serverId) }
    }

    func networkChanged(online: Bool) { real.networkChanged(online: online) }

    func roomListPrefs() -> RoomListPrefs { real.roomListPrefs() }

    func setRoomListPrefs(_ prefs: RoomListPrefs) { real.setRoomListPrefs(prefs) }

    private func recording(_ account: any AccountCalls) -> any AccountCalls {
        RecordingAccount(
            account, keep: { self.keep($0) }, see: { list in self.lock.withLock { self.seenLists.append(list) } })
    }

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

extension RecordingCore: CustomReflectable {
    /// The app's models are dumped by a test, and this with them.
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Gives each list to `see` before the app's observer gets it.
private final class RecordingObserver: AccountObserver {
    private let real: any AccountObserver
    private let see: @Sendable (RoomListSnapshot) -> Void

    init(_ real: any AccountObserver, see: @escaping @Sendable (RoomListSnapshot) -> Void) {
        self.real = real
        self.see = see
    }

    func onState(state: AccountSnapshot) throws { try real.onState(state: state) }

    func onRoomList(list: RoomListSnapshot) throws {
        see(list)
        try real.onRoomList(list: list)
    }

    func onNotice(notice: AccountNotice) throws { try real.onNotice(notice: notice) }
}

/// A real account that gives the errors of its sign-ins to `keep` and the lists it publishes to `see`.
private final class RecordingAccount: AccountCalls {
    private let real: any AccountCalls
    private let keep: @Sendable (any Error) -> Void
    private let see: @Sendable (RoomListSnapshot) -> Void

    init(
        _ real: any AccountCalls, keep: @escaping @Sendable (any Error) -> Void,
        see: @escaping @Sendable (RoomListSnapshot) -> Void
    ) {
        self.real = real
        self.keep = keep
        self.see = see
    }

    func serverId() -> String { real.serverId() }

    func info() -> AccountInfo { real.info() }

    func state() -> AccountSnapshot { real.state() }

    func roomList() -> RoomListSnapshot { real.roomList() }

    func setObserver(_ observer: (any AccountObserver)?) {
        real.setObserver(observer.map { RecordingObserver($0, see: see) })
    }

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

    func setRoomFilter(_ filter: String) { real.setRoomFilter(filter) }

    func fetchAsset(_ url: String) async throws -> Asset { try await real.fetchAsset(url) }

    private func keepingErrors<T>(_ call: () async throws -> T) async throws -> T {
        do {
            return try await call()
        } catch {
            keep(error)
            throw error
        }
    }
}
