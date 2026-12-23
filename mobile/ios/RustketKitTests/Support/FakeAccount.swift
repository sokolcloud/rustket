import Foundation
import RustketCore

@testable import RustketKit

/// An account whose calls the test answers. As in the facade, `state()` shows a call's result when
/// the call returns; the observer is told only by the test (`publish`, `notify`).
final class FakeAccount: AccountCalls, @unchecked Sendable {
    /// The number of the sign-in, from 1, and its password, which the fake itself never keeps.
    typealias Login = @Sendable (_ number: Int, _ password: String) async throws -> LoginOutcome

    let id: String
    private let lock = NSLock()
    private var shownInfo: AccountInfo
    private var shownState: AccountSnapshot
    private var shownList: RoomListSnapshot
    private var currentObserver: (any AccountObserver)?
    private var madeCalls: [String] = []
    private var readCount = 0
    private var users: [String] = []
    private var loginAnswer: Login?
    private var logoutAnswer: (@Sendable () async throws -> Void)?
    private var reloadAnswer: (@Sendable () async throws -> LoginOptions)?

    init(_ id: String = "a", state: AccountSnapshot? = nil) {
        self.id = id
        shownInfo = Records.info(id)
        shownState = state ?? Records.state(id: id)
        shownList = Records.list()
    }

    // What the test sees.

    /// The calls that do something, in order: "setObserver", "removeObserver", "login", "logout",
    /// "logoutEverywhere", "reload", "reconnect".
    var calls: [String] { lock.withLock { madeCalls } }
    /// How often the info, the state or the list was read.
    var reads: Int { lock.withLock { readCount } }
    /// The users of the sign-ins, in order.
    var signIns: [String] { lock.withLock { users } }
    var observer: (any AccountObserver)? { lock.withLock { currentObserver } }

    // What the test sets. An answer that is not set succeeds and changes the phase.

    func set(_ info: AccountInfo) { lock.withLock { shownInfo = info } }

    func set(_ state: AccountSnapshot) { lock.withLock { shownState = state } }

    func set(_ list: RoomListSnapshot) { lock.withLock { shownList = list } }

    /// The next revision of the state in another phase.
    func move(to phase: AccountPhase) {
        lock.withLock { shownState = Records.state(shownState.revision + 1, id: id, phase: phase) }
    }

    func onLogin(_ answer: @escaping Login) { lock.withLock { loginAnswer = answer } }

    func onLogout(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { logoutAnswer = answer } }

    func onReload(_ answer: @escaping @Sendable () async throws -> LoginOptions) {
        lock.withLock { reloadAnswer = answer }
    }

    /// Gives the observer the state and the list as they are.
    func publish() throws {
        let (observer, state, list) = lock.withLock { (currentObserver, shownState, shownList) }
        try observer?.onState(state: state)
        try observer?.onRoomList(list: list)
    }

    func notify(_ notice: AccountNotice) throws {
        try observer?.onNotice(notice: notice)
    }

    // AccountCalls

    func serverId() -> String { id }

    func info() -> AccountInfo { read { shownInfo } }

    func state() -> AccountSnapshot { read { shownState } }

    func roomList() -> RoomListSnapshot { read { shownList } }

    func setObserver(_ observer: (any AccountObserver)?) {
        let old = lock.withLock {
            madeCalls.append(observer == nil ? "removeObserver" : "setObserver")
            defer { currentObserver = observer }
            return currentObserver
        }
        // Let go outside the lock.
        _ = old
    }

    func loginPassword(user: String, password: String) async throws -> LoginOutcome {
        let (number, answer) = lock.withLock {
            madeCalls.append("login")
            users.append(user)
            return (users.count, loginAnswer)
        }
        if let answer { return try await answer(number, password) }
        move(to: .signedIn)
        return .signedIn
    }

    func reloadLoginOptions() async throws -> LoginOptions {
        let answer = lock.withLock {
            madeCalls.append("reload")
            return reloadAnswer
        }
        return try await answer?() ?? Records.options
    }

    func logout(everywhere: Bool) async throws {
        let answer = lock.withLock {
            madeCalls.append(everywhere ? "logoutEverywhere" : "logout")
            return logoutAnswer
        }
        if let answer { return try await answer() }
        move(to: .signedOut(reason: nil))
    }

    func reconnect() { lock.withLock { madeCalls.append("reconnect") } }

    private func read<T>(_ value: () -> T) -> T {
        lock.withLock {
            readCount += 1
            return value()
        }
    }
}
