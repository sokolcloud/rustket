import Observation
import RustketCore

/// What is on its way of one message. Its row reads it and holds it, as whoever else shows it: all have the same one, and
/// with the last of them it goes.
@MainActor
@Observable
public final class MessageState {
    public private(set) var changes: [MessageChange] = []
    /// One of them has been under way for half a second: a ring stands at the row.
    public private(set) var isSlow = false

    nonisolated init() {}

    public func isUnderWay(_ kind: MessageChange.Kind) -> Bool { changes.contains { $0.kind == kind } }

    /// The chip takes no tap.
    public func isUnderWay(_ chip: ReactionChip) -> Bool { changes.contains(where: chip.change.isSame) }

    fileprivate func set(_ changes: [MessageChange], isSlow: Bool) {
        if self.changes != changes { self.changes = changes }
        if self.isSlow != isSlow { self.isSlow = isSlow }
    }
}

extension MessageState: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The changes of messages that an account has asked for. They belong to no page: a room that is left, another page and
/// the background end none of them. Each is asked for once, and its end is told once, unless the session has ended.
@MainActor
public final class MessageChanges {
    /// From when on a change is shown by a ring.
    static let patience = Duration.milliseconds(500)

    /// A message is the same one in its room and in its thread.
    private struct Place: Hashable, Unprinted {
        let rid: String
        let message: String
    }

    private struct Held {
        weak var state: MessageState?
    }

    @MainActor
    private final class Running {
        let chat: Chat
        let message: String
        /// Whom the core is asked for.
        let row: String
        let room: String
        let change: MessageChange
        let state: MessageState
        let isOfList: Bool
        var isSlow = false
        var timer: Task<Void, Never>?
        var ended: Ended?

        init(
            _ message: String, by row: String, in chat: Chat, room: String, _ change: MessageChange,
            _ state: MessageState, isOfList: Bool
        ) {
            (self.message, self.row, self.chat, self.room, self.change, self.state) = (
                message, row, chat, room, change, state
            )
            self.isOfList = isOfList
        }
    }

    private struct Failure: Sendable, Unprinted {
        let error: any Error
        let send: SendAvailability
        let isNotLoaded: Bool
    }

    /// `error`: nil: it is done; `send`: the header's then.
    typealias Ended = @MainActor (_ error: (any Error)?, _ send: SendAvailability?) -> Void

    /// Of each change that has ended.
    var told: @MainActor (ChangeTold) -> Void = { _ in }

    private let tracker: CallTracker
    private let clock: ModelClock
    private let log: @Sendable (String) -> Void
    private var running: [Running] = []
    private var states: [Place: Held] = [:]
    private var most = 256
    private var isClosed = false
    /// While a sign-out is asked for: what has ended since then.
    private var kept: [ChangeTold]?
    private var sessions = 0

    init(tracker: CallTracker, clock: ModelClock, log: @escaping @Sendable (String) -> Void) {
        self.tracker = tracker
        self.clock = clock
        self.log = log
    }

    /// Another one once the session has ended. Nil: it may be ending.
    var session: Int? { kept == nil ? sessions : nil }

    /// How many are on their way.
    var count: Int { running.count }
    /// Of how many messages something is remembered.
    var held: Int { states.count }

    /// What is on its way of this message. To be held as long as it is shown.
    public func state(_ rid: String, _ message: String) -> MessageState {
        let place = Place(rid: rid, message: message)
        if let state = states[place]?.state { return state }
        if states.count >= most {
            sweep()
            most = max(256, states.count * 2)
        }
        let state = MessageState()
        states[place] = Held(state: state)
        return state
    }

    private func sweep() { states = states.filter { $0.value.state != nil } }

    /// False: the same is on its way already, and nothing is said. Once this returns the room may be detached: the
    /// change is asked for all the same. `named`: the room's name. `ended`: whoever asks tells of a failure too. "Mark
    /// unread" is asked for each time: its page went with it, so the person has opened the room again since, and the core
    /// has marked it read after the first. `row`: by which the core knows the thread `message`; nil: by itself.
    @discardableResult
    func begin(
        _ change: MessageChange, of message: String, by row: String? = nil, atMs: Int64? = nil, in room: any RoomCalls,
        named name: String, ended: Ended? = nil
    ) -> Bool {
        begin(change, of: message, by: row, in: room, named: name, isOfList: false, ended: ended) { one in
            room.beginChange()
            return { [tracker, row = one.row] in await Self.ask(change, row, atMs, room, tracker) }
        }
    }

    /// The same of a thread in the list of the threads of `room`, whose own handle knows only the threads among its
    /// rows. Whoever asks for it on another page meanwhile finds it on its way.
    @discardableResult
    func begin(
        _ change: MessageChange, of thread: String, in room: any RoomCalls, by list: any ThreadListCalls,
        named name: String
    ) -> Bool {
        guard case .follow(let on) = change else { return false }
        return begin(change, of: thread, by: nil, in: room, named: name, isOfList: true, ended: nil) { _ in
            list.beginChange()
            return { [tracker] in
                try? await tracker.run { () -> Failure? in
                    defer { list.endChange() }
                    do {
                        try await list.followThread(thread, follow: on)
                        return nil
                    } catch {
                        return Failure(error: error, send: room.snapshot().header.send, isNotLoaded: false)
                    }
                }
            }
        }
    }

    private func begin(
        _ change: MessageChange, of message: String, by row: String?, in room: any RoomCalls, named name: String,
        isOfList: Bool, ended: Ended?, _ asks: (Running) -> @Sendable () async -> Failure?
    ) -> Bool {
        let chat = room.chat
        let state = state(chat.rid, message)
        guard !isClosed, change == .markUnread || !state.changes.contains(where: change.isSame) else { return false }
        let one = Running(message, by: row ?? message, in: chat, room: name, change, state, isOfList: isOfList)
        one.ended = ended
        running.append(one)
        show(state)
        time(one)
        let ask = asks(one)
        Task { [weak self] in
            let failure = await ask()
            self?.ended(one, failure)
        }
        return true
    }

    /// Nil: it is done.
    private static func ask(
        _ change: MessageChange, _ message: String, _ atMs: Int64?, _ room: any RoomCalls, _ tracker: CallTracker
    ) async -> Failure? {
        try? await tracker.run { () -> Failure? in
            defer { room.endChange() }
            do {
                try await change.ask(room, message)
                return nil
            } catch {
                let now = room.snapshot()
                return Failure(
                    error: error, send: now.header.send,
                    isNotLoaded: now.standing(message, atMs: atMs) == .notLoaded)
            }
        }
    }

    private func time(_ one: Running) {
        let until = clock.now() + Self.patience
        one.timer = Task { [weak self, weak one, clock] in
            do { try await clock.wait(until) } catch { return }
            guard let self, let one, !Task.isCancelled else { return }
            one.isSlow = true
            show(one.state)
        }
    }

    private func show(_ state: MessageState) {
        let all = running.filter { $0.state === state }
        state.set(all.map(\.change), isSlow: all.contains(where: \.isSlow))
    }

    private func ended(_ one: Running, _ failure: Failure?) {
        // Of a session that has ended nothing is told.
        guard let index = running.firstIndex(where: { $0 === one }) else { return }
        running.remove(at: index)
        one.timer?.cancel()
        show(one.state)
        if let ended = one.ended {
            if let failure { log("message not changed: \(ErrorName.of(failure.error))") }
            ended(failure?.error, failure?.send)
            if failure != nil { return }
        }
        var end = ChangeTold.End.done
        // To be gone is what a deletion wants. Of a message that is only not loaded the core says the same.
        if let failure, !(one.change == .delete && ChangeFailure.isGone(failure.error) && !failure.isNotLoaded) {
            log("message not changed: \(ErrorName.of(failure.error))")
            if ChangeFailure.isEnd(failure.error) { return }
            end = .failed(
                isCertain: !ChangeFailure.mayHaveHappened(failure.error),
                ChangeFailure.text(
                    one.change, failure.error, send: failure.send, isNotLoaded: failure.isNotLoaded))
        }
        let ended = ChangeTold(
            chat: one.chat, room: one.room, message: one.message, change: one.change, end: end,
            isOfList: one.isOfList)
        if kept == nil { told(ended) } else { kept?.append(ended) }
    }

    /// A sign-out is asked for. Until its answer, which is `drop()` or `release()`, nothing is told.
    func hold() { if kept == nil { kept = [] } }

    /// The sign-out was refused, and the person is signed in still: they hear what has ended meanwhile.
    func release() {
        let all = kept ?? []
        kept = nil
        for one in all { told(one) }
    }

    /// Whoever asked is not signed in any more. The calls go on to their end, and nobody hears of it.
    func drop() {
        let all = running
        running = []
        kept = nil
        sessions += 1
        for one in all {
            one.timer?.cancel()
            show(one.state)
        }
        sweep()
    }

    func close() {
        isClosed = true
        drop()
        states = [:]
        told = { _ in }
    }
}

extension MessageChanges: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
