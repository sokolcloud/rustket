import RustketCore

/// What decides whether a timeline asks for older messages.
struct PagePlace: Equatable, Sendable, Unprinted {
    /// The oldest message of a timeline.
    struct Oldest: Equatable, Sendable, Unprinted {
        let epoch: UInt64
        /// Nil: no message is loaded.
        let id: String?
    }

    let oldest: Oldest
    let hasMore: Bool
    let isLoading: Bool
    let hasFailed: Bool

    init(_ snapshot: TimelineSnapshot) {
        oldest = Oldest(epoch: snapshot.epoch, id: snapshot.rows.first?.id)
        hasMore = snapshot.hasMoreBefore
        isLoading = snapshot.loadingBefore
        hasFailed = snapshot.historyError != nil
    }

    /// A page can be asked for. A failed one has its "Retry".
    var isOpen: Bool { hasMore && !isLoading && !hasFailed }
}

/// Asks once for each oldest message: a page that showed nothing does not ask for the next by itself.
struct PagingTrigger: Unprinted {
    private var last: PagePlace.Oldest?

    mutating func asks(_ drawn: PagePlace) -> Bool {
        guard drawn.isOpen, drawn.oldest != last else { return false }
        last = drawn.oldest
        return true
    }
}

enum ResetRules {
    /// Whether the lines of `shown` stay although `next`, which has nothing to show yet, has begun another
    /// timeline. For the core's second load after an offline start, which begins with an empty one.
    static func keeps(_ shown: TimelineSnapshot, over next: TimelineSnapshot) -> Bool {
        next.epoch != shown.epoch && !shown.rows.isEmpty && next.rows.isEmpty && next.loadingBefore
            && !next.firstPageLoaded && next.historyError == nil && next.header.encryption.body == nil
    }
}

enum LoadMoreRules {
    /// The oldest message after a page was asked for, when it is still the one from before although older ones
    /// exist: the way up offers "Load older messages" there.
    static func stalled(before: PagePlace, after: PagePlace) -> PagePlace.Oldest? {
        after.hasMore && after.oldest == before.oldest ? after.oldest : nil
    }

    static func offers(_ drawn: PagePlace, stalled: PagePlace.Oldest?) -> Bool {
        drawn.isOpen && drawn.oldest == stalled
    }
}
