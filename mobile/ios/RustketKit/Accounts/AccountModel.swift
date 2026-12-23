import Observation
import RustketCore

public struct ShownNotice: Identifiable, Equatable, Sendable {
    public let id: Int
    public let notice: AccountNotice
}

/// One configured server.
@MainActor
@Observable
public final class AccountModel: Identifiable {
    /// The server's id.
    public let id: String
    /// Read again with every state: the server's version changes without a signal of its own.
    public private(set) var info: AccountInfo
    public private(set) var state: AccountSnapshot
    public private(set) var roomList: RoomListSnapshot
    /// Oldest first, at most the newest 100.
    public private(set) var notices: [ShownNotice] = []
    /// Of the last sign-in; gone once the account is signed in.
    public private(set) var signInError: LocalizedText?
    public private(set) var signingIn = false
    public private(set) var signingOut = false

    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any AccountCalls)?
    @ObservationIgnored private var feed: AccountFeed?
    @ObservationIgnored private var nextNotice = 0

    private static let maxNotices = 100

    init(calls: any AccountCalls, tracker: CallTracker, log: @escaping @Sendable (String) -> Void) {
        self.calls = calls
        self.tracker = tracker
        self.log = log
        id = calls.serverId()
        info = calls.info()
        state = calls.state()
        roomList = calls.roomList()
        let feed = AccountFeed(
            calls: calls,
            onState: { [weak self] in self?.show($0) },
            onRoomList: { [weak self] in self?.roomList = $0 },
            onNotice: { [weak self] in self?.add($0) })
        self.feed = feed
        // The revisions already shown.
        feed.offer(state)
        feed.offer(roomList)
    }

    /// The server's login options are here.
    public var canSignIn: Bool { state.login?.options != nil }

    /// One at a time. A second factor or a confirmation that the server asks for shows in
    /// `state.login`.
    public func signIn(user: String, password: String) async {
        guard let calls, !signingIn else { return }
        signInError = nil
        signingIn = true
        var failure: LocalizedText?
        do {
            _ = try await tracker.run { try await calls.loginPassword(user: user, password: password) }
        } catch {
            log("sign-in failed: \(ErrorName.of(error))")
            failure = Sentences.told(error)
        }
        guard self.calls != nil else { return }
        signInError = failure
        signingIn = false
        readState()
    }

    /// One at a time. Signs out on this device also when the server cannot be asked; the sentence
    /// says that it did not confirm.
    @discardableResult
    public func signOut() async -> LocalizedText? {
        guard let calls, !signingOut else { return nil }
        signInError = nil
        signingOut = true
        var failure: LocalizedText?
        do {
            try await tracker.run { try await calls.logout(everywhere: false) }
        } catch {
            log("sign-out not confirmed: \(ErrorName.of(error))")
            failure = Sentences.afterSignOut(error)
        }
        guard self.calls != nil else { return failure }
        signingOut = false
        readState()
        return failure
    }

    /// A failure shows in `state.login?.optionsError`.
    public func reloadLoginOptions() async {
        guard let calls else { return }
        do {
            _ = try await tracker.run { try await calls.reloadLoginOptions() }
        } catch {
            log("login options not loaded: \(ErrorName.of(error))")
        }
        readState()
    }

    public func reconnect() {
        calls?.reconnect()
    }

    public func dismissNotice(_ id: Int) {
        guard calls != nil else { return }
        notices.removeAll { $0.id == id }
    }

    func close() {
        feed?.close()
        feed = nil
        calls = nil
    }

    /// The facade's state shows a call's result when the call returns; the observer brings it later.
    private func readState() {
        guard let calls else { return }
        feed?.offer(calls.state())
    }

    private func show(_ state: AccountSnapshot) {
        guard let calls else { return }
        // Empty for a server that is gone: what was shown stays.
        let next = calls.info()
        if !next.url.isEmpty { info = next }
        self.state = state
        if state.phase == .signedIn { signInError = nil }
    }

    private func add(_ notice: AccountNotice) {
        notices.append(ShownNotice(id: nextNotice, notice: notice))
        nextNotice += 1
        if notices.count > Self.maxNotices { notices.removeFirst() }
    }
}

extension AccountModel: CustomReflectable {
    /// `dump` would print the server, the user and the rooms.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
