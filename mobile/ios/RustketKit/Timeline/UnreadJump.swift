import RustketCore

/// One way back through the older pages, to the first unread message as a rule, until its row is loaded. It moves
/// nothing itself.
@MainActor
final class UnreadJump {
    enum End: Equatable, Sendable, Unprinted {
        /// The message is loaded.
        case message(String)
        /// None is named: the oldest loaded one.
        case oldest
        /// No page came. `wasRefused`: the server or the connection failed, which the timeline shows too.
        case failed(wasRefused: Bool)
        case tooFar
    }

    /// What became of a page that was asked for.
    enum Page: Equatable, Sendable, Unprinted {
        /// It has come, also when it shows nothing; the timeline since then.
        case came(epoch: UInt64, version: UInt64)
        /// Another one is under way, or there is none.
        case none
        case limited(retryAfterMs: UInt64?)
        case failed
    }

    private enum State {
        /// For a timeline at rest.
        case waiting
        case asking(JumpRules.Place)
        case coming(epoch: UInt64, version: UInt64)
        /// The page was not asked for: whether another one brings something.
        case watching(JumpRules.Place)
        case resting
        case ended
    }

    /// How long a timeline may stay the same after a page that was not asked for.
    private static let patience = Duration.seconds(2)

    private let clock: ModelClock
    private let timeline: @MainActor () -> TimelineSnapshot?
    private let page: @MainActor (@escaping @MainActor (Page) -> Void) -> Void
    private let next: @MainActor (TimelineSnapshot) -> JumpRules.Step
    private let ended: @MainActor (End) -> Void
    private var state = State.waiting
    private var timer: Task<Void, Never>?
    private var pages = 0
    private var waits = 0

    /// `timeline`: the newest, nil while there is none to go by; `page` asks for an older page; `next`: what is to
    /// be done with a timeline at rest; `ended` is called once, never after `cancel()`.
    init(
        clock: ModelClock, timeline: @escaping @MainActor () -> TimelineSnapshot?,
        page: @escaping @MainActor (@escaping @MainActor (Page) -> Void) -> Void,
        next: @escaping @MainActor (TimelineSnapshot) -> JumpRules.Step = JumpRules.next,
        ended: @escaping @MainActor (End) -> Void
    ) {
        self.clock = clock
        self.timeline = timeline
        self.page = page
        self.next = next
        self.ended = ended
    }

    func start() { step() }

    func cancel() {
        timer?.cancel()
        timer = nil
        state = .ended
    }

    /// Another timeline has come.
    func changed() {
        guard let now = timeline() else { return }
        switch state {
        case .waiting: step()
        case .coming(let epoch, let version):
            if now.epoch > epoch || now.epoch == epoch && now.version >= version { step() }
        case .watching(let before):
            if JumpRules.Place(now) != before { step() }
        case .asking, .resting, .ended: break
        }
    }

    private func step() {
        timer?.cancel()
        state = .waiting
        // Until the first page is there the core names no message.
        guard let now = timeline(), !now.loadingBefore, now.firstPageLoaded || now.historyError != nil else { return }
        switch next(now) {
        case .scroll(let id): end(.message(id))
        case .oldest: end(.oldest)
        case .loadOlder:
            guard pages < JumpRules.mostPages else { return end(.tooFar) }
            pages += 1
            state = .asking(JumpRules.Place(now))
            page { [weak self] in self?.answered($0) }
        }
    }

    private func answered(_ page: Page) {
        guard case .asking(let before) = state else { return }
        switch page {
        case .came(let epoch, let version):
            state = .coming(epoch: epoch, version: version)
            changed()
        case .none:
            state = .watching(before)
            after(Self.patience) { $0.gaveUp() }
            changed()
        case .limited(let retryAfterMs):
            guard waits < JumpRules.mostWaits else { return end(.failed(wasRefused: true)) }
            waits += 1
            pages -= 1
            state = .resting
            after(JumpRules.rest(retryAfterMs)) { $0.step() }
        case .failed: end(.failed(wasRefused: true))
        }
    }

    private func gaveUp() {
        // The other page is still under way.
        if timeline()?.loadingBefore ?? true { return step() }
        end(.failed(wasRefused: false))
    }

    private func after(_ time: Duration, _ then: @escaping @MainActor (UnreadJump) -> Void) {
        let until = clock.now() + time
        timer = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled else { return }
            then(self)
        }
    }

    private func end(_ end: End) {
        cancel()
        ended(end)
    }
}

extension UnreadJump: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
