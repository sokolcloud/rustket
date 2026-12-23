/// When the confirmation's "Sign in" works: the question has been on screen for a second without a
/// break and without a touch. So a tap that was meant for something else, or made before anybody could
/// read who it is, does not sign in.
public struct ConfirmGate: Sendable {
    public static let delay = Duration.seconds(1)

    private let delay: Duration
    private var id: UInt64?
    private var since: ContinuousClock.Instant?

    public init(delay: Duration = ConfirmGate.delay) {
        self.delay = delay
    }

    /// The question `id` can be seen; again while it can: nothing changes.
    public mutating func shown(_ id: UInt64, at now: ContinuousClock.Instant) {
        guard self.id != id || since == nil else { return }
        self.id = id
        since = now
    }

    /// Something lies over it, or the app is not in front.
    public mutating func hidden() {
        since = nil
    }

    /// During the wait a touch starts it again; after it, nothing.
    public mutating func touched(at now: ContinuousClock.Instant) {
        if let since, now - since < delay { self.since = now }
    }

    /// To be asked at the tap itself, not at the last drawing.
    public func accepts(_ id: UInt64, at now: ContinuousClock.Instant) -> Bool {
        guard self.id == id, let since else { return false }
        return now - since >= delay
    }

    /// Until `accepts`, while the question stays; zero when it does.
    public func wait(_ id: UInt64, at now: ContinuousClock.Instant) -> Duration {
        guard self.id == id, let since else { return delay }
        return max(.zero, delay - (now - since))
    }
}
