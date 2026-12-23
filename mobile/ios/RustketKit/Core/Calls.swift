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
    func reloadLoginOptions() async throws -> LoginOptions
    func logout(everywhere: Bool) async throws
    func reconnect()
}

protocol CoreCalls: LifeCalls, TermsCalls, AddServerCalls {
    func appSettings() -> AppSettings
    func accounts() -> [AccountInfo]
    func account(_ serverId: String) throws -> any AccountCalls
    func networkChanged(online: Bool)
}
