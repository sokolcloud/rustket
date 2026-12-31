import RustketCore

/// Called on Rust's thread `rustket-cb`: holds only the streams' continuations, yields and returns.
final class RoomRelay: RoomObserver {
    private let timelines: AsyncStream<TimelineSnapshot>.Continuation
    private let ends: AsyncStream<RoomClosedReason>.Continuation
    private let uploads: AsyncStream<RoomClosedReason?>.Continuation

    init(
        timelines: AsyncStream<TimelineSnapshot>.Continuation, ends: AsyncStream<RoomClosedReason>.Continuation,
        uploads: AsyncStream<RoomClosedReason?>.Continuation
    ) {
        self.timelines = timelines
        self.ends = ends
        self.uploads = uploads
    }

    func onTimeline(timeline: TimelineSnapshot) throws { timelines.yield(timeline) }

    func onClosed(reason: RoomClosedReason) throws {
        ends.yield(reason)
        uploads.yield(reason)
    }

    /// Only that there is a list: `RoomCalls.uploads()` can be newer by the time that somebody looks.
    func onUploads(uploads: [UploadRow]) throws { self.uploads.yield(nil) }

    func finish() {
        timelines.finish()
        ends.finish()
    }
}

/// Tells the main actor that the list of a handle's files is another one. It can go on when the page of the room has
/// gone, for the files that are on their way.
@MainActor
final class UploadNews {
    private let end: @Sendable () -> Void
    private var hasCome = false
    private var ended: RoomClosedReason?
    private var changed: (@MainActor () -> Void)?
    private var closed: (@MainActor (RoomClosedReason) -> Void)?
    /// `RoomFeed.close` leaves it.
    var isKept = false

    fileprivate init(_ news: AsyncStream<RoomClosedReason?>, end: @escaping @Sendable () -> Void) {
        self.end = end
        Task { [weak self] in for await end in news { self?.come(end) } }
    }

    private func come(_ reason: RoomClosedReason?) {
        if let reason {
            ended = reason
            closed?(reason)
        } else {
            hasCome = true
            changed?()
        }
    }

    /// At once when a list has come already, or the end. After that no list comes any more.
    func listen(
        _ changed: @escaping @MainActor () -> Void, closed: @escaping @MainActor (RoomClosedReason) -> Void
    ) {
        (self.changed, self.closed) = (changed, closed)
        if hasCome { changed() }
        if let ended { closed(ended) }
    }

    func close() {
        (changed, closed) = (nil, nil)
        end()
    }
}

/// Brings one open room's observer calls to the main actor. It is made before the room is opened and goes with
/// it from one model to the next: what comes while nobody listens is given to whoever listens then. A timeline
/// is not compared with the one before: its version says nothing of the header, the typing or a name.
@MainActor
final class RoomFeed {
    let relay: RoomRelay
    let uploads: UploadNews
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
        // The end is the last that comes, and takes the place of a list that nobody has looked at yet.
        let news = AsyncStream.makeStream(of: RoomClosedReason?.self, bufferingPolicy: .bufferingNewest(1))
        relay = RoomRelay(timelines: timelines.continuation, ends: ends.continuation, uploads: news.continuation)
        uploads = UploadNews(news.stream) { news.continuation.finish() }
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
        if !uploads.isKept { uploads.close() }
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
