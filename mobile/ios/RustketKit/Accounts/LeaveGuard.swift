import Observation
import RustketCore

/// What the person leaves: signs out, or removes the workspace.
public enum Leave: Hashable, Sendable { case signOut, remove }

public struct LeaveAsk: Identifiable, Equatable, Sendable {
    /// The core is asked, the warning shows, the removal's own question shows.
    public enum Step: Hashable, Sendable { case asking, warning, confirm }

    public let id: Int
    public let serverId: String
    public let leave: Leave
    public let step: Step

    fileprivate func at(_ step: Step) -> LeaveAsk {
        LeaveAsk(id: id, serverId: serverId, leave: leave, step: step)
    }
}

/// Before a sign-out or a removal: both delete an encryption password that was not saved yet, so the
/// core is asked whether one waits, and the person is warned. No answer in time and an error count
/// as one. Without one the sign-out goes on at once and the removal shows its question. After that
/// question the core is asked once more, unless the person was warned: a password may have been made
/// meanwhile.
@MainActor
@Observable
public final class LeaveGuard {
    /// One at a time.
    public private(set) var ask: LeaveAsk?

    @ObservationIgnored let bound: Duration
    @ObservationIgnored private let pending: @MainActor (String) async throws -> Bool
    @ObservationIgnored private let shown: @MainActor (Leave, String) -> Bool
    @ObservationIgnored private let leave: @MainActor (Leave, String) -> Void
    @ObservationIgnored private let changed: @MainActor (Change) -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Of the last question to the core: the answers to the ones before it are dropped.
    @ObservationIgnored private var number = 0
    /// The person went on from the warning.
    @ObservationIgnored private var warned = false
    /// The removal's own question was answered: nothing is asked any more.
    @ObservationIgnored private var decided = false
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var closed = false

    /// `asked`: the person began to leave; `stayed`: the question is gone and nothing is left.
    enum Change { case asked, stayed }

    /// `pending` asks the core for a server id, `shown` says whether that workspace is on screen and there
    /// is something to leave, and `leave` does it; `changed` runs after `ask` has changed. The closures are
    /// kept after `close()`, so they must not hold the core.
    init(
        bound: Duration = .seconds(5), pending: @escaping @MainActor (String) async throws -> Bool,
        shown: @escaping @MainActor (Leave, String) -> Bool, leave: @escaping @MainActor (Leave, String) -> Void,
        changed: @escaping @MainActor (Change) -> Void = { _ in }, log: @escaping @Sendable (String) -> Void
    ) {
        self.bound = bound
        self.pending = pending
        self.shown = shown
        self.leave = leave
        self.changed = changed
        self.log = log
    }

    public func ask(_ leave: Leave, serverId: String) {
        guard !closed, ask == nil, shown(leave, serverId) else { return }
        (warned, decided) = (false, false)
        askCore(LeaveAsk(id: number + 1, serverId: serverId, leave: leave, step: .asking))
        changed(.asked)
    }

    /// The warning's "anyway": the sign-out goes on, the removal shows its question unless that was
    /// answered before the warning.
    public func goOn() {
        guard let ask, ask.step == .warning else { return }
        warned = true
        proceed(ask)
    }

    /// The removal's "Remove". Not warned: the core is asked again first.
    public func confirmed() {
        guard let ask, ask.step == .confirm else { return }
        decided = true
        if warned { proceed(ask) } else { askCore(ask.at(.asking)) }
    }

    /// An answer still coming is dropped.
    public func cancel() {
        stay()
    }

    /// After every change of what is on screen, and of an account: a question about another workspace
    /// goes, and one about a sign-out once the account is signed out.
    func screenChanged() {
        if let ask, !shown(ask.leave, ask.serverId) { stay() }
    }

    func close() {
        closed = true
        end()
    }

    private func askCore(_ next: LeaveAsk) {
        ask = next
        number += 1
        let question = number
        // Beside each other: the call cannot be stopped.
        Task { await answer(next.serverId, to: question) }
        timer = Task { [weak self, bound] in
            guard (try? await Task.sleep(for: bound)) != nil else { return }
            self?.answered(question, waits: true, "leaving: no answer in time")
        }
    }

    private func answer(_ serverId: String, to question: Int) async {
        // Cancelled or closed before this task ran.
        guard ask != nil, number == question else { return }
        do {
            answered(question, waits: try await pending(serverId))
        } catch {
            answered(question, waits: true, "leaving: not answered: \(ErrorName.of(error))")
        }
    }

    private func answered(_ question: Int, waits: Bool, _ problem: String? = nil) {
        guard let ask, number == question, ask.step == .asking else { return }
        timer?.cancel()
        if let problem { log(problem) }
        guard shown(ask.leave, ask.serverId) else { return stay() }
        if waits {
            self.ask = ask.at(.warning)
        } else {
            proceed(ask)
        }
    }

    private func proceed(_ ask: LeaveAsk) {
        if ask.leave == .remove, !decided {
            self.ask = ask.at(.confirm)
        } else {
            end()
            leave(ask.leave, ask.serverId)
        }
    }

    private func stay() {
        guard ask != nil else { return }
        end()
        changed(.stayed)
    }

    private func end() {
        timer?.cancel()
        timer = nil
        ask = nil
    }
}

extension LeaveGuard: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
