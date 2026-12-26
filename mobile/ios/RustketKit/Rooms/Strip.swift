import RustketCore

/// When the strip above the rooms shows and what it counts, with the time handed in.
///
/// Two times: since when the state is there, which its countdowns run from, and since when the strip
/// has had something to say without a break, which its delay runs from. A new state does not start the
/// second again: when "Retry" counts the attempts from the first anew, the strip would go and come.
struct Strip: Unprinted {
    typealias Time = ContinuousClock.Instant

    struct Drawn: Unprinted {
        let state: AccountSnapshot
        let at: Time
    }

    /// What stands in the strip; nil: it is not shown. Stays while held.
    private(set) var drawn: Drawn?
    /// It has shown and there is still something to say, also while it waits again after a return: the core
    /// keeps what it knew before the connection was lost, so what is known of people is old until then.
    private(set) var hasShown = false
    /// Nil without a session.
    private var latest: Drawn?
    private var since: Time?
    /// It has waited long enough, and stays until there is nothing to say.
    private var isDue = false
    private var isHeld = false
    private var isInFront = false

    mutating func show(_ state: AccountSnapshot, at: Time, now: Time) {
        latest = Drawn(state: state, at: at)
        update(now)
    }

    /// The session ended.
    mutating func drop() {
        self = Strip(isInFront: isInFront)
    }

    mutating func hold(_ held: Bool, now: Time) {
        isHeld = held
        update(now)
    }

    /// In the background the strip goes and its delay starts again at the return: the state is
    /// "suspended" all that time.
    mutating func scene(inFront: Bool, now: Time) {
        isInFront = inFront
        update(now)
    }

    mutating func update(_ now: Time) {
        let hasLines =
            latest.map { !ListRules.strip($0.state, elapsedMs: 0, saved: Self.saved($0)).isEmpty } ?? false
        if let latest, hasLines, isInFront {
            let since = since ?? now
            self.since = since
            if since.duration(to: now) >= ListRules.stripDelay(latest.state) { isDue = true }
        } else {
            since = nil
            isDue = false
        }
        if !isHeld { drawn = isDue ? latest : nil }
        hasShown = hasLines && (hasShown || drawn != nil)
    }

    /// When something of it changes by itself: the delay ends, or a countdown shows its next second.
    func next(after now: Time) -> Time? {
        var times: [Time] = []
        if let latest, let since, !isDue, !isHeld {
            times.append(since.advanced(by: ListRules.stripDelay(latest.state)))
        }
        if let drawn, isInFront { times += Self.countdowns(drawn.state).compactMap { $0.nextSecond(drawn.at, now) } }
        return times.min()
    }

    /// `savedRows`: the messages of the room below are saved ones; nobody knows since when.
    func lines(now: Time, savedRows: Bool = false, time: (Int64) -> String) -> [StatusLine] {
        guard let drawn else { return [] }
        let isLive = drawn.state.phase != .suspended && drawn.state.connection == .online
        return ListRules.strip(
            drawn.state, elapsedMs: drawn.at.duration(to: now).wholeMilliseconds,
            saved: Self.saved(drawn, time: time) ?? (savedRows && !isLive ? SavedLine(time: nil) : nil))
    }

    private static func saved(_ drawn: Drawn, time: (Int64) -> String = { _ in "" }) -> SavedLine? {
        drawn.state.savedData.map { SavedLine(time: $0.atMs.map(time)) }
    }

    private struct Countdown {
        let ms: UInt64

        /// The line rounds up: it shows `ceil(left)` seconds. Nil once the time is up.
        func nextSecond(_ start: Time, _ now: Time) -> Time? {
            let elapsed = max(0, start.duration(to: now).wholeMilliseconds)
            let left = Int64(clamping: ms) - elapsed
            guard left > 0 else { return nil }
            return start.advanced(by: .milliseconds(elapsed + (left - 1) % 1000 + 1))
        }
    }

    private static func countdowns(_ state: AccountSnapshot) -> [Countdown] {
        var all: [Countdown] = []
        if state.phase != .suspended, case .reconnecting(_, let ms?, _) = state.connection {
            all.append(Countdown(ms: ms))
        }
        if case .retrying(_, let ms, _) = state.sync { all.append(Countdown(ms: ms)) }
        return all
    }
}
