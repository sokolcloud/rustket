import RustketCore

/// Called on Rust's thread `rustket-cb`: holds only the streams' continuations, yields and returns.
final class RoomRelay: RoomObserver {
    private let timelines: AsyncStream<TimelineSnapshot>.Continuation
    private let ends: AsyncStream<RoomClosedReason>.Continuation

    init(
        timelines: AsyncStream<TimelineSnapshot>.Continuation, ends: AsyncStream<RoomClosedReason>.Continuation
    ) {
        self.timelines = timelines
        self.ends = ends
    }

    func onTimeline(timeline: TimelineSnapshot) throws { timelines.yield(timeline) }

    func onClosed(reason: RoomClosedReason) throws { ends.yield(reason) }

    /// Nothing can be sent yet.
    func onUploads(uploads: [UploadRow]) throws {}

    func finish() {
        timelines.finish()
        ends.finish()
    }
}

/// Brings one open room's observer calls to the main actor. It is made before the room is opened and goes with
/// it from one model to the next: what comes while nobody listens is given to whoever listens then. A timeline
/// is not compared with the one before: its version says nothing of the header, the typing or a name.
@MainActor
final class RoomFeed {
    let relay: RoomRelay
    /// They end after `close()`.
    private(set) var consumers: [Task<Void, Never>] = []

    private var newest: TimelineSnapshot?
    private var end: RoomClosedReason?
    private var onTimeline: (@MainActor (TimelineSnapshot) -> Void)?
    private var onClosed: (@MainActor (RoomClosedReason) -> Void)?
    private var isClosed = false

    init() {
        let timelines = AsyncStream.makeStream(of: TimelineSnapshot.self, bufferingPolicy: .bufferingNewest(1))
        let ends = AsyncStream.makeStream(of: RoomClosedReason.self, bufferingPolicy: .unbounded)
        relay = RoomRelay(timelines: timelines.continuation, ends: ends.continuation)
        consumers = [
            Task { [weak self] in
                for await timeline in timelines.stream { self?.take(timeline) }
            },
            Task { [weak self] in
                for await reason in ends.stream { self?.take(reason) }
            },
        ]
    }

    /// Gives at once what has come already.
    func listen(
        onTimeline: @escaping @MainActor (TimelineSnapshot) -> Void,
        onClosed: @escaping @MainActor (RoomClosedReason) -> Void
    ) {
        guard !isClosed else { return }
        self.onTimeline = onTimeline
        self.onClosed = onClosed
        if let newest { onTimeline(newest) }
        if let end { onClosed(end) }
    }

    /// Whoever listened gets nothing more; what comes is kept for the next one.
    func pause() {
        onTimeline = nil
        onClosed = nil
    }

    /// A finished stream still gives what it has buffered: `take` drops it.
    func close() {
        isClosed = true
        pause()
        newest = nil
        relay.finish()
    }

    private func take(_ timeline: TimelineSnapshot) {
        guard !isClosed else { return }
        newest = timeline
        onTimeline?(timeline)
    }

    private func take(_ reason: RoomClosedReason) {
        guard !isClosed else { return }
        end = reason
        onClosed?(reason)
    }
}

// `dump` would print the messages, also those that a stream still holds.

extension RoomRelay: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension RoomFeed: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
