import RustketCore

/// The way of the phone's address for notifications into the core. Whether it is wanted is `PushRules.wanted`, read when
/// an event is handled and not when it was made. Wanted: the system is asked for it, and what it answers is given to the
/// core, which registers it with every server. Not wanted: the core forgets it and the system gives the app nothing any
/// more. Not known yet: neither.
///
/// The events are handled one at a time, in their order, by one task.
@MainActor
final class PushTokens {
    enum Event: Sendable {
        /// Before it nothing happens.
        case started
        case switched
        /// The app came to the front, or the system's question was answered.
        case check
        /// What the accounts' phases say has changed.
        case accounts
        case token(PushToken)
        case failed
    }

    private let platform: any PushPlatform
    private let name: String
    private let tracker: CallTracker
    /// Nil once closed: the core ends only with its last reference.
    private var calls: (any CoreCalls)?
    private let isOn: @MainActor () -> Bool
    private let phases: @MainActor () -> [AccountPhase]
    private let onFailed: @MainActor (Bool) -> Void
    private let log: @Sendable (String) -> Void

    private let events: AsyncStream<Event>.Continuation
    private var isStarted = false
    /// The core has an address given since the last event that asked, cleared or could not decide.
    private var isGiven = false
    /// Nothing was asked for and no address came since the last clear. False at the start: an earlier process may have
    /// registered.
    private var isCleared = false

    /// `name`: of `PushEnvironment`; `onFailed` hears that the system gave no address, and when that is over. The
    /// closures are kept after `close()`, so they must not hold the core.
    init(
        platform: any PushPlatform, name: String, calls: any CoreCalls, tracker: CallTracker,
        isOn: @escaping @MainActor () -> Bool, phases: @escaping @MainActor () -> [AccountPhase],
        onFailed: @escaping @MainActor (Bool) -> Void, log: @escaping @Sendable (String) -> Void
    ) {
        self.platform = platform
        self.name = name
        self.calls = calls
        self.tracker = tracker
        self.isOn = isOn
        self.phases = phases
        self.onFailed = onFailed
        self.log = log
        let (stream, events) = AsyncStream.makeStream(of: Event.self)
        self.events = events
        Task { [weak self] in
            for await event in stream { await self?.handle(event) }
        }
        platform.connect(
            token: { [weak self] in self?.send(.token($0)) }, failed: { [weak self] in self?.send(.failed) })
    }

    deinit { events.finish() }

    func send(_ event: Event) {
        if calls != nil { events.yield(event) }
    }

    /// No event is handled any more, also none that waits. A call under way runs to its end.
    func close() {
        calls = nil
        events.finish()
    }

    private func handle(_ event: Event) async {
        guard calls != nil else { return }
        if case .started = event { isStarted = true }
        guard isStarted else { return }
        if case .switched = event { onFailed(false) }
        var isAllowed = false
        if isOn() { isAllowed = await platform.permission() == .granted }
        guard let calls else { return }
        // After the wait: both may be others by now.
        switch PushRules.wanted(isOn: isOn(), isAllowed: isAllowed, phases: phases()) {
        case true?: await want(event, calls)
        case false?: await clear(event, calls)
        case nil: leave(event)
        }
    }

    private func want(_ event: Event, _ calls: any CoreCalls) async {
        switch event {
        case .token(let token): await give(token, calls)
        // The next check asks again.
        case .failed:
            log("no push token from the system")
            onFailed(true)
        // Another account came or went while one stays signed in.
        case .accounts where isGiven: break
        case .started, .switched, .check, .accounts:
            (isGiven, isCleared) = (false, false)
            platform.register()
        }
    }

    private func give(_ token: PushToken, _ calls: any CoreCalls) async {
        (isGiven, isCleared) = (false, false)
        let name = name
        do {
            try await tracker.run { try await calls.setPushToken(token, appName: name) }
        } catch {
            return log("push token not given: \(ErrorName.of(error))")
        }
        guard self.calls != nil else { return }
        isGiven = true
        onFailed(false)
        log("push token given")
    }

    /// Once, until something is asked for or a token comes, which is then not kept anywhere.
    private func clear(_ event: Event, _ calls: any CoreCalls) async {
        if case .token = event { isCleared = false }
        guard !isCleared else { return }
        (isGiven, isCleared) = (false, true)
        onFailed(false)
        // First: it holds whatever becomes of the core's call.
        platform.unregister()
        do {
            try await tracker.run { try await calls.clearPushToken() }
            log("push token cleared")
        } catch {
            log("push token not cleared: \(ErrorName.of(error))")
        }
    }

    /// The event `accounts` asks for what is not decided now, also for the token that came too early.
    private func leave(_ event: Event) {
        switch event {
        case .accounts: break
        case .token: (isGiven, isCleared) = (false, false)
        case .started, .switched, .check, .failed: isGiven = false
        }
    }
}

extension PushTokens: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
