import RustketCore

/// Called on Rust's thread `rustket-cb`: holds only the streams' continuations, yields and returns.
final class AccountRelay: AccountObserver {
    private let states: AsyncStream<AccountSnapshot>.Continuation
    private let lists: AsyncStream<RoomListSnapshot>.Continuation
    private let notices: AsyncStream<AccountNotice>.Continuation

    init(
        states: AsyncStream<AccountSnapshot>.Continuation, lists: AsyncStream<RoomListSnapshot>.Continuation,
        notices: AsyncStream<AccountNotice>.Continuation
    ) {
        self.states = states
        self.lists = lists
        self.notices = notices
    }

    func onState(state: AccountSnapshot) throws { states.yield(state) }

    func onRoomList(list: RoomListSnapshot) throws { lists.yield(list) }

    func onNotice(notice: AccountNotice) throws { notices.yield(notice) }

    func finish() {
        states.finish()
        lists.finish()
        notices.finish()
    }
}

/// Brings one account's observer calls to the main actor, each state and list only when it is not
/// older than the one before.
@MainActor
final class AccountFeed {
    /// They end after `close()`.
    private(set) var consumers: [Task<Void, Never>] = []

    private let onState: @MainActor (AccountSnapshot) -> Void
    private let onRoomList: @MainActor (RoomListSnapshot) -> Void
    private let onNotice: @MainActor (AccountNotice) -> Void
    private let relay: AccountRelay
    /// Nil once closed: the core ends only with its last reference.
    private var calls: (any AccountCalls)?
    private var stateRevision: UInt64 = 0
    private var listRevision: UInt64 = 0

    init(
        calls: any AccountCalls, onState: @escaping @MainActor (AccountSnapshot) -> Void,
        onRoomList: @escaping @MainActor (RoomListSnapshot) -> Void,
        onNotice: @escaping @MainActor (AccountNotice) -> Void
    ) {
        let states = AsyncStream.makeStream(of: AccountSnapshot.self, bufferingPolicy: .bufferingNewest(1))
        let lists = AsyncStream.makeStream(of: RoomListSnapshot.self, bufferingPolicy: .bufferingNewest(1))
        let notices = AsyncStream.makeStream(of: AccountNotice.self, bufferingPolicy: .unbounded)
        self.calls = calls
        self.onState = onState
        self.onRoomList = onRoomList
        self.onNotice = onNotice
        relay = AccountRelay(
            states: states.continuation, lists: lists.continuation, notices: notices.continuation)
        consumers = [
            Task { [weak self] in
                for await state in states.stream { self?.offer(state) }
            },
            Task { [weak self] in
                for await list in lists.stream { self?.offer(list) }
            },
            Task { [weak self] in
                for await notice in notices.stream { self?.offer(notice) }
            },
        ]
        // Last: the facade sends the state and the list again to a new observer.
        calls.setObserver(relay)
    }

    /// A state read after a call: same rule as one from the stream.
    func offer(_ state: AccountSnapshot) {
        guard calls != nil, state.revision >= stateRevision else { return }
        stateRevision = state.revision
        onState(state)
    }

    func offer(_ list: RoomListSnapshot) {
        guard calls != nil, list.revision >= listRevision else { return }
        listRevision = list.revision
        onRoomList(list)
    }

    /// The list as it is now: once a session's state is there, no older session's.
    func readList() {
        guard let calls else { return }
        offer(calls.roomList())
    }

    /// A finished stream still gives what it has buffered: `offer` drops it.
    func close() {
        guard let calls else { return }
        self.calls = nil
        calls.setObserver(nil)
        relay.finish()
    }

    /// The state is read first: it comes through a stream of its own, so the one the facade published
    /// before the notice may not be here yet.
    private func offer(_ notice: AccountNotice) {
        guard let calls else { return }
        offer(calls.state())
        onNotice(notice)
    }
}

// `dump` would print the rooms and notices that a stream still holds.

extension AccountRelay: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension AccountFeed: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
