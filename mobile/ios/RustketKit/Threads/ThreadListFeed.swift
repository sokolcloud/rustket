import RustketCore

/// Called on Rust's thread `rustket-cb`: holds only the streams' continuations, yields and returns.
final class ThreadListRelay: ThreadListObserver {
    private let lists: AsyncStream<ThreadListSnapshot>.Continuation
    private let ends: AsyncStream<RoomClosedReason>.Continuation

    init(lists: AsyncStream<ThreadListSnapshot>.Continuation, ends: AsyncStream<RoomClosedReason>.Continuation) {
        (self.lists, self.ends) = (lists, ends)
    }

    func onThreads(list: ThreadListSnapshot) throws { lists.yield(list) }

    func onClosed(reason: RoomClosedReason) throws { ends.yield(reason) }

    func finish() {
        lists.finish()
        ends.finish()
    }
}

/// Brings the observer calls of one list of threads to the main actor. It is made before the list is asked for: what
/// comes before `listen` is given then.
@MainActor
final class ThreadListFeed {
    let relay: ThreadListRelay
    private let lists: AsyncStream<ThreadListSnapshot>
    private let ends: AsyncStream<RoomClosedReason>
    private var isClosed = false

    init() {
        let lists = AsyncStream.makeStream(of: ThreadListSnapshot.self, bufferingPolicy: .bufferingNewest(1))
        let ends = AsyncStream.makeStream(of: RoomClosedReason.self, bufferingPolicy: .unbounded)
        relay = ThreadListRelay(lists: lists.continuation, ends: ends.continuation)
        (self.lists, self.ends) = (lists.stream, ends.stream)
    }

    /// Once.
    func listen(
        onList: @escaping @MainActor (ThreadListSnapshot) -> Void,
        onClosed: @escaping @MainActor (RoomClosedReason) -> Void
    ) {
        Task { [weak self, lists] in
            for await list in lists where self?.isClosed == false { onList(list) }
        }
        Task { [weak self, ends] in
            for await reason in ends where self?.isClosed == false { onClosed(reason) }
        }
    }

    /// A finished stream still gives what it has buffered: nobody hears of it.
    func close() {
        isClosed = true
        relay.finish()
    }
}

// `dump` would print the messages, also those that a stream still holds.

extension ThreadListRelay: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension ThreadListFeed: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
