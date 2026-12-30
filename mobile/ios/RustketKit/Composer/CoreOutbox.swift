import RustketCore

/// A message that the core has taken and not sent yet, or one of before this start that is over (`isSettled`). It is the
/// core's then, also over the end of the process: it goes out by itself or fails there.
struct CoreMessage: Equatable, Sendable, Unprinted {
    let chat: Chat
    let id: String
    /// False: the core has it in memory only.
    let isOnDisk: Bool
    /// The room is not there any more, and the message does not go out. The core names it until the process ends.
    var isRoomGone = false
    /// Only of a room that is gone, and nil also there when the core never knew it.
    var roomName: String?
    /// The core had it at its start, and it does not wait any more: the server has it, or it was thrown away. The core
    /// names it on in this session.
    var isSettled = false
    /// It was not sent, and the core does not send it by itself. Of a reply also where nobody can open its thread any
    /// more.
    var isFailed = false

    var rid: String { chat.rid }

    /// Only the person can do something about it, and could.
    var waitsForPerson: Bool { isFailed && !isRoomGone && !isSettled }
}

/// Asks the core which messages it has, also of rooms that nobody has open, and tells the store: one that was there and
/// is gone was sent, or thrown away. The first question of a session waits for nothing of ours: the core sends at once
/// what it has. Before its answer nothing that was left behind comes back into a field.
@MainActor
final class CoreOutbox {
    /// After an error.
    static let pause = Duration.seconds(30)
    /// From a question until the core counts as silent.
    static let patience = Duration.seconds(5)

    /// It throws `CancellationError` also when whoever was signed in at the call is not any more: what the core has
    /// lost with the session is not sent.
    typealias Ask = @MainActor () async throws -> [CoreMessage]

    private let ask: Ask
    private let store: TextStore
    private let clock: ModelClock
    private let log: @Sendable (String) -> Void
    /// `AccountSnapshot.keptRevision`: of the newest state, and as it was before the last question. The answer may be
    /// older than a number that is read after it.
    private var newest: UInt64 = 0
    private var asked: UInt64 = 0
    /// In this session.
    private var hasAsked = false
    private var isAsking = false
    private var isAskedAgain = false
    private var hasFailed = false
    private var again: Task<Void, Never>?
    private var doubt: Task<Void, Never>?
    /// Goes up with each session.
    private var session = 0

    init(_ ask: @escaping Ask, store: TextStore, clock: ModelClock, log: @escaping @Sendable (String) -> Void) {
        self.ask = ask
        self.store = store
        self.clock = clock
        self.log = log
    }

    /// By any state that says who is signed in.
    func begin() { if !hasAsked { look() } }

    /// By any state: what the core has is another list than at the last question.
    func take(_ number: UInt64) {
        newest = number
        if newest > asked { look() }
    }

    /// The core may have something else by now, or our own messages are others. One question at a time.
    func look() {
        again?.cancel()
        again = nil
        guard store.isAskable else { return }
        hasAsked = true
        doubtSoon()
        guard !isAsking else {
            isAskedAgain = true
            return
        }
        let (session, messages) = (session, store.numbered)
        asked = newest
        isAsking = true
        Task {
            await run(messages, in: session)
            // Else the next session has a question of its own.
            guard session == self.session else { return }
            isAsking = false
            guard isAskedAgain else { return }
            isAskedAgain = false
            look()
        }
    }

    private func doubtSoon() {
        guard doubt == nil else { return }
        let until = clock.now() + Self.patience
        doubt = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled else { return }
            doubt = nil
            store.coreIsSilent()
        }
    }

    private func isAnswered() {
        doubt?.cancel()
        doubt = nil
    }

    private func run(_ asked: Set<Int>, in session: Int) async {
        do {
            let kept = try await ask()
            guard session == self.session else { return }
            isAnswered()
            hasFailed = false
            store.coreHas(kept, of: asked)
        } catch {
            guard session == self.session else { return }
            isAnswered()
            // Somebody else is here by now, or nobody, or the core rests: the account hears of it soon.
            if !(error is CancellationError) {
                if !hasFailed { log("messages of the core not looked up: \(ErrorName.of(error))") }
                hasFailed = true
            }
            var isUnread = false
            if case .Storage? = error as? FfiError { isUnread = true }
            store.coreIsSilent(isUnread: isUnread)
            askAgain()
        }
    }

    private func askAgain() {
        again?.cancel()
        let until = clock.now() + Self.pause
        again = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            if !Task.isCancelled { self?.look() }
        }
    }

    /// The session is over: no answer counts any more, and a question that has none does not hold up the next session.
    func ended() {
        session += 1
        (hasAsked, isAsking, isAskedAgain) = (false, false, false)
        again?.cancel()
        again = nil
        isAnswered()
    }
}
