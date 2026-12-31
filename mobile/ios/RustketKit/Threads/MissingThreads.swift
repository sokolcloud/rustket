import RustketCore

/// Finds out for an open room which of its threads are gone while a text of the person's waits there and nobody has a
/// handle of them, which would hear of it. The server is asked for the first message once it is not among the room's
/// rows: once for each opening of the room, and once more each time that it leaves them, for the rows can also have
/// moved on. Only the answer that the thread is gone counts: one whose first message was removed lives on with its
/// replies. After an error the next opening asks again.
@MainActor
final class MissingThreads {
    /// Nil once the page is over.
    private var calls: (any RoomCalls)?
    private let tracker: CallTracker
    private let threads: @MainActor () -> Set<String>
    private let isGone: @MainActor (String) -> Void
    private let log: @Sendable (String) -> Void
    /// Nil before the server's first page is there.
    private var room: TimelineSnapshot?
    /// Since they were among the rows last.
    private var asked: Set<String> = []
    private var running: Task<Void, Never>?

    /// `threads`: those that may be asked for now.
    init(
        _ calls: any RoomCalls, tracker: CallTracker, threads: @escaping @MainActor () -> Set<String>,
        isGone: @escaping @MainActor (String) -> Void, log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.tracker = tracker
        self.threads = threads
        self.isGone = isGone
        self.log = log
    }

    func look(_ room: TimelineSnapshot) {
        self.room = room.firstPageLoaded && !room.savedRows ? room : nil
        go()
    }

    func go() {
        guard calls != nil, running == nil, next() != nil else { return }
        running = Task {
            await run()
            running = nil
        }
    }

    func end() {
        calls = nil
        running?.cancel()
    }

    private func next() -> String? {
        guard let room else { return nil }
        var missing = threads()
        guard !missing.isEmpty || !asked.isEmpty else { return nil }
        for row in room.rows {
            missing.remove(row.id)
            asked.remove(row.id)
        }
        return missing.subtracting(asked).min()
    }

    private func run() async {
        // What was so at the tap or the timeline may be over: the thread's own handle may have told its end since.
        while let calls, let thread = next() {
            asked.insert(thread)
            do {
                let isOver = try await tracker.run { try await calls.threadIsGone(thread) }
                guard self.calls != nil else { return }
                guard isOver else { continue }
                // It is being opened, which tells of it; or that does not come about, and it is asked for again.
                if threads().contains(thread) { isGone(thread) } else { asked.remove(thread) }
            } catch {
                guard self.calls != nil else { return }
                log("first message of a thread not looked up: \(ErrorName.of(error))")
            }
        }
    }
}

extension MissingThreads: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
