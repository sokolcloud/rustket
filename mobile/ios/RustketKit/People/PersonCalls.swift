import RustketCore

/// The calls of an account about people: a card, what is done to a person, a report. As `MessageChanges` they belong to
/// no page: a closed card, a room that is left and the background end none of them, and nothing is asked again by itself.
/// That one knows a message of a room and has its state for a row; here there may be no room, and whoever asked reads the
/// end first.
@MainActor
final class PersonCalls {
    /// Nil once closed: the core of an account ends only with its last reference.
    private var account: (any AccountCalls)?
    private let tracker: CallTracker
    /// While a sign-out is asked for: what has ended since then.
    private var kept: [@MainActor () -> Void]?
    private var sessions = 0
    /// How many are on their way.
    private(set) var count = 0

    init(_ account: any AccountCalls, tracker: CallTracker) {
        self.account = account
        self.tracker = tracker
    }

    /// Nobody signs out just now.
    var isFree: Bool { account != nil && kept == nil }

    func card(_ who: UserRef, in rid: String?) async throws -> UserCard {
        guard let account else { throw FfiError.AccountStopped }
        count += 1
        defer { count -= 1 }
        return try await tracker.run { try await account.userCard(who, in: rid) }
    }

    /// Once this returns the page of `room` may go: the call is made all the same. `ended`: not of a session that has
    /// ended.
    func ask<T: Sendable>(
        in room: (any RoomCalls)? = nil, _ call: @escaping @Sendable (any AccountCalls) async throws -> T,
        ended: @escaping @MainActor (Result<T, any Error>) -> Void
    ) {
        guard let account else { return }
        let session = sessions
        count += 1
        room?.beginChange()
        Task { [weak self, tracker] in
            let end: Result<T, any Error>
            do {
                let value = try await tracker.run { () async throws -> T in
                    defer { room?.endChange() }
                    return try await call(account)
                }
                end = .success(value)
            } catch {
                end = .failure(error)
            }
            self?.finished(session) { ended(end) }
        }
    }

    private func finished(_ session: Int, _ tell: @escaping @MainActor () -> Void) {
        count -= 1
        if session == sessions { tells(tell) }
    }

    /// Now, or once a sign-out that is asked for was refused.
    func tells(_ tell: @escaping @MainActor () -> Void) { if kept == nil { tell() } else { kept?.append(tell) } }

    /// As `MessageChanges.hold()`.
    func hold() { if kept == nil { kept = [] } }

    /// The sign-out was refused.
    func release() {
        let all = kept ?? []
        kept = nil
        for tell in all { tell() }
    }

    /// Whoever asked is not signed in any more.
    func drop() {
        kept = nil
        sessions += 1
    }

    func close() {
        account = nil
        drop()
    }
}

extension PersonCalls: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
