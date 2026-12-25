import Foundation
import RustketCore

// The facade's calls that the models make, behind protocols that tests answer. No facade object
// leaves the Kit: a call that returns one returns a protocol too.

protocol LifeCalls: AnyObject, Sendable {
    func beginSuspended()
    func start() async throws -> [AccountInfo]
    func suspend() async throws
    func resume()
    func secretsStatus() async throws -> SecretsStatus
}

protocol TermsCalls: AnyObject, Sendable {
    /// Also answers before `start`.
    func termsPending() -> Bool
    /// Throws when the acceptance was not saved.
    func acceptTerms() async throws
}

/// A probed server that can be added.
protocol CandidateCalls: AnyObject, Sendable {
    func info() -> ServerCandidateInfo
}

protocol AddServerCalls: AnyObject, Sendable {
    func probeServer(_ url: String) async throws -> any CandidateCalls
    /// Blocks in the facade: made off the main actor.
    func addServer(_ candidate: any CandidateCalls) async throws -> any AccountCalls
}

protocol AccountCalls: AnyObject, Sendable {
    func serverId() -> String
    func info() -> AccountInfo
    func state() -> AccountSnapshot
    func roomList() -> RoomListSnapshot
    func setObserver(_ observer: (any AccountObserver)?)
    func loginPassword(user: String, password: String) async throws -> LoginOutcome
    func submitTwoFactorCode(_ code: String) async throws -> LoginOutcome
    func resendEmailCode() async throws
    func cancelLogin()
    /// Nil: the server's web app.
    func beginBrowserLogin(service: String?) async throws -> BrowserLoginRequest
    func confirmAccount(id: UInt64, accept: Bool) async throws -> LoginOutcome
    func reloadLoginOptions() async throws -> LoginOptions
    /// Whether an encryption password that a sign-out or a removal deletes was not saved yet.
    func encryptionPendingPassphrase() async throws -> Bool
    func logout(everywhere: Bool) async throws
    func reconnect()
    /// No answer: a later list carries the filter.
    func setRoomFilter(_ filter: String)
    /// A picture of this server; at most 8 MiB, up to 120 s.
    func fetchAsset(_ url: String) async throws -> Asset
    /// The first timeline is given to `observer` before this returns; the first page follows by itself. The
    /// room is there until `detach()`, also one that nobody waits for any more.
    func openRoom(_ rid: String, observer: any RoomObserver) async throws -> any RoomCalls
}

/// An open room. What the person has seen is told by `ShownReporter` alone: it marks the room as read.
protocol RoomCalls: AnyObject, Sendable {
    func rid() -> String
    /// As last published; copies every row.
    func snapshot() -> TimelineSnapshot
    /// False at the start and while a page is loading. True also when all that came is hidden.
    func loadOlder() async throws -> Bool
    /// Queued, as `messageShown`. By itself `true` already marks some rooms as read.
    func setVisible(_ visible: Bool)
    /// All between the oldest and the newest message told of since `setVisible(true)` counts as seen. `viewing`: of
    /// the timeline whose lines are laid out; with another number than the core's own it counts nothing.
    func messageShown(_ messageId: String, viewing: UInt64)
    /// From then on the room waits for nothing, also when this throws.
    func markRead(includeThreads: Bool) async throws
    /// No callback begins afterwards.
    func detach()
}

protocol CoreCalls: LifeCalls, TermsCalls, AddServerCalls {
    func appSettings() -> AppSettings
    func accounts() -> [AccountInfo]
    func account(_ serverId: String) throws -> any AccountCalls
    /// The only reader of a `rocketchat://` address.
    func handleUrl(_ url: String) async throws -> LinkOutcome
    func removeServer(_ serverId: String) async throws
    func networkChanged(online: Bool)
    /// One set for all accounts. Before `start` the defaults, and a change is ignored.
    func roomListPrefs() -> RoomListPrefs
    func setRoomListPrefs(_ prefs: RoomListPrefs)
}
