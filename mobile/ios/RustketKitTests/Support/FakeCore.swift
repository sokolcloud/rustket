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
    private var removed: [String] = []
    private var removeAnswer: (@Sendable () async throws -> Void)?
    private var given: [String] = []
    private var prefs = RoomListPrefs(groupByType: true, unreadOnTop: false, sort: .activity, realNames: nil)
    private var prefsAnswer: (@Sendable () -> Void)?
    private var writtenPrefs: [RoomListPrefs] = []
    private var marksOnOpen = false
    private var ruleAnswer: (@Sendable () -> Void)?
    private var writtenRules: [Bool] = []
    private var notifies = true
    private var settingsAnswer: (@Sendable () -> Void)?
    private var writtenNotifies: [Bool] = []
    private var givenTokens: [(token: String, name: String)] = []
    private var clears = 0
    private var pushFailure: (any Error)?
    private var noteAnswer: (@Sendable (_ userInfo: String) -> PushNote?)?
    private var keepsUser = false
    private var linkAnswer: (@Sendable (_ link: String) async throws -> LinkOutcome)?

    init(_ accounts: [FakeAccount] = [], pending: Bool = false) {
        known = accounts
        self.pending = pending
    }

    // What the test sees.

    var networkReports: [Bool] { lock.withLock { reports } }
    var settingsRead: Int { lock.withLock { settingsReads } }
    var termsSaves: Int { lock.withLock { saves } }

    /// The ids of the removals asked for, in order.
    var removals: [String] { lock.withLock { removed } }

    func fake(_ id: String) -> FakeAccount? { lock.withLock { known.first { $0.id == id } } }

    // What the test sets.

    /// Runs before the server goes; when it throws, the server stays.
    func onRemove(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { removeAnswer = answer } }

    /// The links handed over, in order.
    var links: [String] { lock.withLock { given } }

    /// Without an answer a link is ignored.
    func onLink(_ answer: @escaping @Sendable (_ link: String) async throws -> LinkOutcome) {
        lock.withLock { linkAnswer = answer }
    }

    /// The settings of the room list that were saved, in order.
    var savedPrefs: [RoomListPrefs] { lock.withLock { writtenPrefs } }

    /// Runs in the call that saves them, off the main actor.
    func onPrefs(_ answer: @escaping @Sendable () -> Void) { lock.withLock { prefsAnswer = answer } }

    /// "Mark rooms as read when I open them", as it was saved, in order.
    var savedRules: [Bool] { lock.withLock { writtenRules } }

    /// Runs in the call that saves it, off the main actor.
    func onRule(_ answer: @escaping @Sendable () -> Void) { lock.withLock { ruleAnswer = answer } }

    /// The switch of the notifications, as it was saved, in order.
    var savedNotifications: [Bool] { lock.withLock { writtenNotifies } }

    func setNotifications(_ on: Bool) { lock.withLock { notifies = on } }

    /// Runs in the call that saves the settings, off the main actor.
    func onSettings(_ answer: @escaping @Sendable () -> Void) { lock.withLock { settingsAnswer = answer } }

    /// The push tokens given, in hex, with the names they were given under, in order.
    var pushTokens: [String] { lock.withLock { givenTokens.map(\.token) } }
    var pushNames: [String] { lock.withLock { givenTokens.map(\.name) } }
    var pushClears: Int { lock.withLock { clears } }

    /// Runs in the call that reads a notification, off the main actor. Without an answer it is of nobody here.
    func onNote(_ answer: @escaping @Sendable (_ userInfo: String) -> PushNote?) {
        lock.withLock { noteAnswer = answer }
    }

    /// Of an account that is signed out only for want of its token.
    func keepUser() { lock.withLock { keepsUser = true } }

    /// Until it is nil the calls about a push token throw this and do nothing.
    func failPush(with error: (any Error)?) { lock.withLock { pushFailure = error } }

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
            return AppSettings(theme: .system, language: language, clock: .device, notifications: notifies)
        }
    }

    func setAppSettings(_ settings: AppSettings) {
        lock.withLock { settingsAnswer }?()
        lock.withLock {
            language = settings.language
            notifies = settings.notifications
            writtenNotifies.append(settings.notifications)
        }
    }

    func accounts() -> [AccountInfo] { lock.withLock { known }.map { $0.info() } }

    func account(_ serverId: String) throws -> any AccountCalls {
        let found = lock.withLock { broken.contains(serverId) ? nil : known.first { $0.id == serverId } }
        guard let found else { throw FfiError.UnknownServer }
        return found
    }

    func handleUrl(_ url: String) async throws -> LinkOutcome {
        let answer = lock.withLock {
            given.append(url)
            return linkAnswer
        }
        return try await answer?(url) ?? .ignored
    }

    func removeServer(_ serverId: String) async throws {
        let answer = lock.withLock {
            removed.append(serverId)
            return removeAnswer
        }
        try await answer?()
        lock.withLock { known.removeAll { $0.id == serverId } }
    }

    func networkChanged(online: Bool) { lock.withLock { reports.append(online) } }

    func roomListPrefs() -> RoomListPrefs { lock.withLock { prefs } }

    func setRoomListPrefs(_ prefs: RoomListPrefs) {
        lock.withLock { prefsAnswer }?()
        lock.withLock {
            self.prefs = prefs
            writtenPrefs.append(prefs)
        }
    }

    func markReadOnOpen() -> Bool { lock.withLock { marksOnOpen } }

    func setMarkReadOnOpen(_ on: Bool) {
        lock.withLock { ruleAnswer }?()
        lock.withLock {
            marksOnOpen = on
            writtenRules.append(on)
        }
    }

    func setPushToken(_ token: PushToken, appName: String) async throws {
        try lock.withLock {
            if let pushFailure { throw pushFailure }
            givenTokens.append((token.hex, appName))
        }
    }

    func clearPushToken() async throws {
        try lock.withLock {
            if let pushFailure { throw pushFailure }
            clears += 1
        }
    }

    func pushNoteApple(_ userInfo: String) -> PushNote? { lock.withLock { noteAnswer }?(userInfo) }

    func pushExpected() -> Bool {
        accounts().contains { info in
            guard case .signedOut? = fake(info.serverId)?.state().phase else { return true }
            return lock.withLock { keepsUser }
        }
    }
}
