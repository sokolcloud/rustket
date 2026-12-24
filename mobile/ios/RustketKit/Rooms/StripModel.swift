import Foundation
import Observation
import RustketCore

/// Time that only runs forward, for what a model waits for and counts. A test moves its own by hand.
struct ModelClock: Sendable {
    let now: @Sendable () -> ContinuousClock.Instant
    /// Returns once the time has come; throws when the task is cancelled.
    let wait: @Sendable (ContinuousClock.Instant) async throws -> Void

    static let system = ModelClock(
        now: { ContinuousClock.now }, wait: { try await Task.sleep(until: $0, clock: ContinuousClock()) })
}

/// The strip above one account's rooms: that the list is not live, and why. It waits for itself, and
/// only while the app is in front.
@MainActor
@Observable
public final class StripModel {
    public private(set) var isShown = false
    /// `Strip.hasShown`.
    fileprivate private(set) var hasShown = false
    /// Grows whenever the lines may be others.
    private var version = 0

    @ObservationIgnored private var strip = Strip()
    @ObservationIgnored private var now: ContinuousClock.Instant
    /// Nil once closed.
    @ObservationIgnored private var clock: ModelClock?
    @ObservationIgnored private var waiting: (until: ContinuousClock.Instant, task: Task<Void, Never>)?

    init(clock: ModelClock) {
        self.clock = clock
        now = clock.now()
    }

    /// What stands in the strip now; empty while it is not shown. `time` says when the saved data was written.
    /// `savedRows`: it stands over a room whose messages are saved ones.
    public func lines(savedRows: Bool = false, time: (Date) -> String) -> [StatusLine] {
        _ = version
        return strip.lines(now: now, savedRows: savedRows) { time(Date(timeIntervalSince1970: Double($0) / 1000)) }
    }

    /// `at`: when the state came.
    func show(_ state: AccountSnapshot, at: ContinuousClock.Instant) {
        change { $0.show(state, at: at, now: $1) }
    }

    func drop() {
        change { strip, _ in strip.drop() }
    }

    func hold(_ held: Bool) {
        change { $0.hold(held, now: $1) }
    }

    func scene(inFront: Bool) {
        change { $0.scene(inFront: inFront, now: $1) }
    }

    func close() {
        clock = nil
        waiting?.task.cancel()
        waiting = nil
    }

    private func change(_ change: (inout Strip, ContinuousClock.Instant) -> Void) {
        guard let clock else { return }
        now = clock.now()
        change(&strip, now)
        let isShown = strip.drawn != nil
        // Most states change nothing here: whoever draws the rooms is not told of them.
        if isShown || self.isShown { version += 1 }
        if isShown != self.isShown { self.isShown = isShown }
        if strip.hasShown != hasShown { hasShown = strip.hasShown }
        plan(clock)
    }

    private func plan(_ clock: ModelClock) {
        let next = strip.next(after: now)
        guard next != waiting?.until else { return }
        waiting?.task.cancel()
        waiting = next.map { next in
            let task = Task { [weak self] in
                do { try await clock.wait(next) } catch { return }
                guard !Task.isCancelled else { return }
                self?.woke()
            }
            return (next, task)
        }
    }

    private func woke() {
        waiting = nil
        change { $0.update($1) }
    }
}

extension StripModel: CustomReflectable {
    /// `dump` would print the server and the user.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension AccountModel {
    /// Whether what is known of people is up to date, one's own status included. Before the first load the
    /// core calls everybody offline, and after a lost connection it keeps the last states, also over the
    /// background: the strip's delay at the return does not make them new.
    public var showsPresence: Bool { rooms.shown.loaded && !strip.isShown && !strip.hasShown }
}
