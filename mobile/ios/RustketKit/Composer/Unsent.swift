import RustketCore

/// What became of the messages that an earlier process or session has left behind in a room, for one visit there. The
/// server is asked, one message after the other, and answers once for each; nothing is sent. Never of a message that is
/// on its way from here: it is not known to the server yet, and would come back while it goes out.
@MainActor
final class Unsent {
    /// After an answer that says nothing.
    static let pause = Duration.seconds(30)

    private let texts: RoomTexts
    /// Nil once the visit is over.
    private var calls: (any RoomCalls)?
    private let tracker: CallTracker
    private let clock: ModelClock
    private var isOnline: Bool
    /// The room as it is, not as it is drawn.
    private let room: @MainActor () -> TimelineSnapshot?
    private let log: @Sendable (String) -> Void
    /// The server's first page is there.
    private var hasPage = false
    /// Asked for without an answer; they are asked for again after a pause or with the next connection.
    private var waiting: Set<Int> = []
    /// Once without an answer, or nobody could be asked. They count as unconfirmed until they have one, also while they
    /// are asked for again.
    private var unsure: Set<Int> = []
    private var isResting = false
    private var running: Task<Void, Never>?
    private var again: Task<Void, Never>?

    init(
        _ texts: RoomTexts, _ calls: any RoomCalls, tracker: CallTracker, clock: ModelClock, isOnline: Bool,
        room: @escaping @MainActor () -> TimelineSnapshot?, log: @escaping @Sendable (String) -> Void
    ) {
        self.texts = texts
        self.calls = calls
        self.tracker = tracker
        self.clock = clock
        self.isOnline = isOnline
        self.room = room
        self.log = log
    }

    var now: TimelineSnapshot? { room() }

    func look(_ room: TimelineSnapshot) {
        hasPage = room.firstPageLoaded && !room.savedRows
        go()
    }

    func online(_ on: Bool) {
        isOnline = on
        if on { waiting = [] }
        go()
    }

    func end() {
        calls = nil
        running?.cancel()
        again?.cancel()
    }

    func go() {
        guard calls != nil else { return }
        defer { tell() }
        guard hasPage, isOnline, texts.coreWord == .known, running == nil, next != nil else { return }
        running = Task {
            await run()
            running = nil
            // Something may have come while the last answer was on its way.
            go()
        }
    }

    private var next: TextStore.Message? { texts.left.first { !waiting.contains($0.number) } }

    private func tell() {
        guard calls != nil else { return }
        let left = Set(texts.left.map(\.number))
        // The core's first answer is as a rule there at once: the note would only flash.
        unsure = !isOnline || isResting || texts.coreWord == .silent ? left : unsure.union(waiting).intersection(left)
        texts.isUnconfirmed(!unsure.isEmpty)
    }

    private func run() async {
        while hasPage, isOnline, texts.coreWord == .known, let calls, let message = next {
            tell()
            guard let id = message.id else {
                texts.comesBack(message, isCertain: false)
                continue
            }
            let error: (any Error)?
            do {
                _ = try await tracker.run { try await calls.locate(id) }
                error = nil
            } catch let refusal {
                error = refusal
            }
            guard self.calls != nil else { return }
            // Its row may have come meanwhile, which knows better.
            _ = room()
            guard texts.left.contains(where: { $0.number == message.number }) else { continue }
            guard let error else {
                texts.found(message)
                continue
            }
            await take(error, message)
        }
    }

    private func take(_ error: any Error, _ message: TextStore.Message) async {
        switch (error as? FfiError)?.info().kind {
        case .refused(.messageGone)?:
            return texts.comesBack(message, isCertain: true)
        case .rateLimited(let retryAfterMs)?:
            // At least a second, whatever it says.
            let until = clock.now() + .milliseconds(max(retryAfterMs ?? 10_000, 1000))
            isResting = true
            tell()
            try? await clock.wait(until)
            isResting = false
            return
        case .server?, .timeout?:
            askAgain()
        default:
            break
        }
        log("message from before not looked up: \(ErrorName.of(error))")
        waiting.insert(message.number)
    }

    private func askAgain() {
        again?.cancel()
        let until = clock.now() + Self.pause
        again = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled else { return }
            waiting = []
            go()
        }
    }
}

extension Unsent: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
