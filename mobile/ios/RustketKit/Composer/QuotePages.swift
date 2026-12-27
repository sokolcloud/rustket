import RustketCore

/// Loads the older pages with the messages that a message quotes, before it goes out: the facade quotes only what is
/// loaded. One way at a time, for one visit to the room.
@MainActor
final class QuotePages {
    enum End {
        /// Nothing more is to be loaded for them: all are there, or one of them is gone.
        case loaded
        case failed
        /// Nobody wants them any more.
        case stopped
    }

    /// For all pages together.
    static let patience = Duration.seconds(60)

    private let clock: ModelClock
    private let timeline: @MainActor () -> TimelineSnapshot?
    private let page: @MainActor (@escaping @MainActor (UnreadJump.Page) -> Void) -> Void
    private var way: UnreadJump?
    private var limit: Task<Void, Never>?
    private var until: ContinuousClock.Instant?
    private var answer: CheckedContinuation<End, Never>?

    /// `timeline` and `page`: as for `UnreadJump`.
    init(
        clock: ModelClock, timeline: @escaping @MainActor () -> TimelineSnapshot?,
        page: @escaping @MainActor (@escaping @MainActor (UnreadJump.Page) -> Void) -> Void
    ) {
        self.clock = clock
        self.timeline = timeline
        self.page = page
    }

    /// `now`: what the core has. The page may not have heard of it yet, and an older timeline does not count: the core may
    /// have begun anew since, or its first page may have taken the place of the saved rows.
    func load(_ quotes: [Quote], since now: TimelineSnapshot) async -> End {
        stop()
        let least = (now.epoch, now.version)
        return await withCheckedContinuation { answer in
            self.answer = answer
            let until = clock.now() + Self.patience
            self.until = until
            limit = Task { [weak self, clock] in
                do { try await clock.wait(until) } catch { return }
                if !Task.isCancelled { self?.end(.failed) }
            }
            let way = UnreadJump(
                clock: clock,
                timeline: { [timeline] in timeline().flatMap { ($0.epoch, $0.version) >= least ? $0 : nil } },
                page: page,
                next: { QuoteRules.needPages(quotes, in: $0) ? .loadOlder : .oldest },
                ended: { [weak self] in self?.ended($0) })
            self.way = way
            way.start()
        }
    }

    /// Another timeline has come.
    func changed() { way?.changed() }

    func stop() { end(.stopped) }

    private func ended(_ end: UnreadJump.End) {
        switch end {
        case .message, .oldest:
            // Asked of the clock: after a time in the background a page can be there before the timer has fired.
            let isLate = until.map { clock.now() > $0 } ?? true
            self.end(isLate ? .failed : .loaded)
        case .failed, .tooFar: self.end(.failed)
        }
    }

    private func end(_ end: End) {
        way?.cancel()
        way = nil
        limit?.cancel()
        limit = nil
        until = nil
        let answer = answer
        self.answer = nil
        answer?.resume(returning: end)
    }
}

extension QuotePages: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
