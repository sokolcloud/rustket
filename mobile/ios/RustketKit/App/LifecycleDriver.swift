import Observation
import RustketCore

public enum StartState: Equatable, Sendable {
    case starting
    case started
    /// The start threw; the sentence to show. `LifecycleDriver.retryStart()` tries again.
    case failed(LocalizedText)
}

/// A move to the background that was reported. It finishes when its `suspend()` has returned, also
/// with an error, and at once when there is nothing to wait for: the start failed or the driver
/// closed. iOS kills an app that holds its background task too long, so it never waits for a retry.
@MainActor
final class BackgroundMove {
    private var isFinished = false
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func finished() async {
        guard !isFinished else { return }
        await withCheckedContinuation { waiting.append($0) }
    }

    fileprivate func finish() {
        isFinished = true
        let ready = waiting
        waiting = []
        for continuation in ready {
            continuation.resume()
        }
    }
}

/// Starts the core, then makes the moves to the background and back strictly one after the other,
/// in one task: `suspend()` on the way out, `resume()` on the way back. A move reported before the
/// start has succeeded waits for it. While the terms are pending the way back resumes nothing
/// (`TermsHold`).
@MainActor
@Observable
public final class LifecycleDriver {
    private enum Move {
        case background(BackgroundMove)
        case foreground
        case accepted
    }

    public private(set) var state: StartState = .starting
    /// The last answer about the secret store: it keeps nothing over a restart, so the person will
    /// have to sign in again.
    public private(set) var secretsInMemory = false
    /// The core was told to go on, and no move to the background was reported since: what it is asked from now on
    /// it does with the network. Later than the scene's `.active`, and not while the terms are pending.
    @ObservationIgnored private(set) var isResumed = false

    /// Nil once closed: the core ends with its last reference, and the app model keeps this object.
    @ObservationIgnored private var calls: (any LifeCalls)?
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let termsPending: @MainActor () -> Bool
    @ObservationIgnored private let started: @MainActor ([AccountInfo]) -> Void
    @ObservationIgnored private let resumed: @MainActor () -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void

    @ObservationIgnored private var loop: Task<Void, Never>?
    @ObservationIgnored private var retry = false
    @ObservationIgnored private var moves: [Move] = []
    /// Set while the loop has nothing to do.
    @ObservationIgnored private var sleeping: CheckedContinuation<Void, Never>?
    /// The background moves somebody may be waiting for, the one being made included.
    @ObservationIgnored private var unfinished: [BackgroundMove] = []
    @ObservationIgnored private var awaitingStart: [CheckedContinuation<Void, Never>] = []

    private var closed: Bool { calls == nil }

    /// `started` gets the accounts before the state says that the core has started; `resumed` is called whenever
    /// `isResumed` comes true. The closures are kept after `close()`, so they must not hold the core.
    init(
        calls: any LifeCalls, tracker: CallTracker, termsPending: @escaping @MainActor () -> Bool,
        started: @escaping @MainActor ([AccountInfo]) -> Void, resumed: @escaping @MainActor () -> Void = {},
        log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.tracker = tracker
        self.termsPending = termsPending
        self.started = started
        self.resumed = resumed
        self.log = log
    }

    /// Works once.
    func launch() {
        guard loop == nil, !closed else { return }
        loop = Task { await run() }
    }

    /// Does nothing unless the start has failed.
    public func retryStart() {
        guard !closed, case .failed = state else { return }
        // At once: a move to the background made now waits for this start.
        state = .starting
        retry = true
        wake()
    }

    /// The move has its place in the order when this returns.
    func moveToBackground() -> BackgroundMove {
        isResumed = false
        let move = BackgroundMove()
        guard !closed else {
            move.finish()
            return move
        }
        if case .failed = state {
            move.finish()
        } else {
            unfinished.append(move)
        }
        add(.background(move))
        return move
    }

    /// Returns when the core is suspended, or cannot be now.
    func background() async {
        await moveToBackground().finished()
    }

    func foreground() {
        add(.foreground)
    }

    /// The terms were accepted: a move to the foreground they held back resumes now, in order with
    /// the other moves.
    func termsAccepted() {
        add(.accepted)
    }

    /// An account became signed in: a store that kept nothing may work again by now.
    func signedIn() {
        if secretsInMemory { readSecrets() }
    }

    /// True once the core has started, through failures and retries; false once the driver is closed.
    func untilStarted() async -> Bool {
        if !closed, state != .started {
            await withCheckedContinuation { awaitingStart.append($0) }
        }
        return !closed
    }

    /// Decides on no further call. One that was handed to the tracker, begun or not, runs to its end
    /// and holds the core until then; `ended()` waits for the loop's, the tracker for all.
    func close() {
        guard !closed else { return }
        calls = nil
        moves = []
        finishMoves()
        releaseAwaitingStart()
        wake()
    }

    /// After `close()`: returns when the loop has ended.
    func ended() async {
        await loop?.value
    }

    private func run() async {
        guard await start() else { return }
        readSecrets()
        var hold = TermsHold()
        while let move = await nextMove() {
            var resumes = false
            switch move {
            case .background(let move):
                await suspend()
                unfinished.removeAll { $0 === move }
                move.finish()
                hold = hold.background()
            case .foreground:
                (hold, resumes) = hold.foreground(pending: termsPending())
            case .accepted:
                (hold, resumes) = hold.accepted(pending: termsPending())
            }
            if resumes {
                calls?.resume()
                readSecrets()
                if !closed, !leavesAgain {
                    isResumed = true
                    resumed()
                }
            }
        }
    }

    /// A move to the background waits for its turn.
    private var leavesAgain: Bool {
        moves.contains { if case .background = $0 { true } else { false } }
    }

    /// Tries until the core has started; false when the driver was closed before.
    private func start() async -> Bool {
        while let calls {
            retry = false
            state = .starting
            calls.beginSuspended()
            do {
                let accounts = try await tracker.run { try await calls.start() }
                guard !closed else { return false }
                started(accounts)
                guard !closed else { return false }
                state = .started
                releaseAwaitingStart()
                return true
            } catch {
                guard !closed else { return false }
                log("start failed: \(ErrorName.of(error))")
                state = .failed(L10n.mobile_app_start_failed(error: Sentences.text(error)))
                finishMoves()
            }
            while !retry, !closed {
                await sleep()
            }
        }
        return false
    }

    private func suspend() async {
        guard let calls else { return }
        do {
            try await tracker.run { try await calls.suspend() }
        } catch {
            log("suspend failed: \(ErrorName.of(error))")
        }
    }

    /// After the start and every resume, and after a sign-in while the store keeps nothing; it also deletes the stored tokens that could not be deleted
    /// before. Beside the moves, not in their order as in the Android app: a keychain that hangs can
    /// hold it for 20 s, and a move to the background that waited for it would outlast the time iOS
    /// grants. The tracker counts it, so `close()` of the app waits for it.
    private func readSecrets() {
        Task {
            // Closed before this task ran.
            guard let calls else { return }
            do {
                let status = try await tracker.run { try await calls.secretsStatus() }
                guard !closed else { return }
                secretsInMemory = status.backend != .platform
            } catch {
                log("secretsStatus failed: \(ErrorName.of(error))")
            }
        }
    }

    private func add(_ move: Move) {
        guard !closed else { return }
        moves.append(move)
        wake()
    }

    /// Nil once the driver is closed.
    private func nextMove() async -> Move? {
        while !closed {
            if !moves.isEmpty { return moves.removeFirst() }
            await sleep()
        }
        return nil
    }

    private func sleep() async {
        await withCheckedContinuation { sleeping = $0 }
    }

    private func wake() {
        sleeping?.resume()
        sleeping = nil
    }

    private func finishMoves() {
        let moves = unfinished
        unfinished = []
        for move in moves {
            move.finish()
        }
    }

    private func releaseAwaitingStart() {
        let ready = awaitingStart
        awaitingStart = []
        for continuation in ready {
            continuation.resume()
        }
    }
}
