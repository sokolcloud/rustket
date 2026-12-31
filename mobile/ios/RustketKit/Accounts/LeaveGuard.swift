import Observation
import RustketCore

/// What the person leaves: signs out, or removes the workspace.
public enum Leave: Hashable, Sendable { case signOut, remove }

/// What goes with it from this phone and cannot be had again.
public enum LeaveLoss: Hashable, Sendable {
    /// An encryption password that was not saved yet, or nobody knows whether there is one.
    case password
    /// What was typed and never sent.
    case drafts
    /// Messages that failed, or that an earlier process or session left behind.
    case messages
    /// Files that were chosen, are on their way or failed.
    case files
}

public struct LeaveAsk: Identifiable, Equatable, Sendable {
    /// The core is asked, the warning shows, the removal's own question shows.
    public enum Step: Hashable, Sendable { case asking, warning, confirm }

    public let id: Int
    public let serverId: String
    public let leave: Leave
    public let step: Step
    /// To be told at this step.
    public let losses: Set<LeaveLoss>

    init(id: Int, serverId: String, leave: Leave, step: Step, losses: Set<LeaveLoss> = []) {
        (self.id, self.serverId, self.leave, self.step, self.losses) = (id, serverId, leave, step, losses)
    }

    fileprivate func at(_ step: Step, _ losses: Set<LeaveLoss> = []) -> LeaveAsk {
        LeaveAsk(id: id, serverId: serverId, leave: leave, step: step, losses: losses)
    }

    /// What there is of drafts, messages and files; nil: none of them.
    private var texts: LocalizedText? {
        let named: [(LeaveLoss, LocalizedText)] = [
            (.drafts, L10n.mobile_leave_drafts), (.messages, L10n.mobile_leave_messages),
            (.files, L10n.mobile_leave_files),
        ]
        let all = named.filter { losses.contains($0.0) }.map(\.1)
        switch all.count {
        case 0: return nil
        case 1: return all[0]
        case 2: return L10n.mobile_leave_two(first: all[0], second: all[1])
        default: return L10n.mobile_leave_three(first: all[0], second: all[1], third: all[2])
        }
    }

    public var title: LocalizedText {
        if step == .confirm { return L10n.app_remove_title }
        guard !losses.contains(.password), let texts else { return L10n.e2e_sign_out_warning_title }
        return L10n.mobile_leave_unsent_title(what: texts)
    }

    /// One under the other. `server`: the workspace's label.
    public func sentences(server: String) -> [LocalizedText] {
        var all: [LocalizedText] = step == .confirm ? [L10n.app_remove_body(server: server)] : []
        if losses.contains(.password) {
            all.append(leave == .signOut ? L10n.mobile_e2e_sign_out_unsure : L10n.mobile_e2e_remove_unsure)
        }
        if let texts { all.append(L10n.mobile_leave_unsent(what: texts)) }
        return all
    }
}

/// Before a sign-out or a removal: both delete an encryption password that was not saved yet, so the
/// core is asked whether one waits, and the person is warned. No answer in time and an error count
/// as one. Both delete what was typed and not sent, and the files that were not, too: the warning says it, or the removal's own question when
/// there is nothing else to warn of. With nothing to lose the sign-out goes on at once and the removal shows its
/// question.
///
/// Whatever would go is named before it goes, however late it came. So after each yes that would be the last one it is
/// looked at again, the texts always and the core as long as no password was named. What is new brings the warning up,
/// with that alone; with nothing new it goes. Each round names something, so there are no more of them than losses.
/// One thing goes unnamed: a message that is still on its way at the last yes. It is not unsent yet.
@MainActor
@Observable
public final class LeaveGuard {
    /// One at a time.
    public private(set) var ask: LeaveAsk?

    @ObservationIgnored let bound: Duration
    @ObservationIgnored private let pending: @MainActor (String) async throws -> Bool
    @ObservationIgnored private let texts: @MainActor (String) -> Set<LeaveLoss>
    @ObservationIgnored private let shown: @MainActor (Leave, String) -> Bool
    @ObservationIgnored private let leave: @MainActor (Leave, String) -> Void
    @ObservationIgnored private let changed: @MainActor (Change) -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Of the last question to the core: the answers to the ones before it are dropped.
    @ObservationIgnored private var number = 0
    /// The person has read that these go.
    @ObservationIgnored private var told: Set<LeaveLoss> = []
    /// The removal's own question was answered: it does not come again.
    @ObservationIgnored private var decided = false
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var closed = false

    /// `asked`: the person began to leave; `stayed`: the question is gone and nothing is left.
    enum Change { case asked, stayed }

    /// `pending` asks the core for a server id, `texts` says which of what was typed there would
    /// go, `shown` says whether that workspace is on screen and there is something to leave, and `leave` does it; `changed` runs after `ask` has changed. The closures are
    /// kept after `close()`, so they must not hold the core.
    init(
        bound: Duration = .seconds(5), pending: @escaping @MainActor (String) async throws -> Bool,
        texts: @escaping @MainActor (String) -> Set<LeaveLoss> = { _ in [] },
        shown: @escaping @MainActor (Leave, String) -> Bool, leave: @escaping @MainActor (Leave, String) -> Void,
        changed: @escaping @MainActor (Change) -> Void = { _ in }, log: @escaping @Sendable (String) -> Void
    ) {
        self.bound = bound
        self.pending = pending
        self.texts = texts
        self.shown = shown
        self.leave = leave
        self.changed = changed
        self.log = log
    }

    public func ask(_ leave: Leave, serverId: String) {
        guard !closed, ask == nil, shown(leave, serverId) else { return }
        (decided, told) = (false, [])
        askCore(LeaveAsk(id: number + 1, serverId: serverId, leave: leave, step: .asking))
        changed(.asked)
    }

    /// The warning's "anyway": the sign-out goes on, the removal shows its question unless that was
    /// answered before the warning.
    public func goOn() {
        guard let ask, ask.step == .warning else { return }
        if ask.leave == .remove, !decided { proceed(ask) } else { lookAgain(ask) }
    }

    /// The removal's "Remove".
    public func confirmed() {
        guard let ask, ask.step == .confirm else { return }
        decided = true
        lookAgain(ask)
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

    /// The person has said yes to all that was told.
    private func lookAgain(_ ask: LeaveAsk) {
        guard told.contains(.password) else { return askCore(ask.at(.asking)) }
        guard !untold(ask).isEmpty else { return proceed(ask) }
        // Another alert, not other words in the one that goes away.
        let question = next(ask.at(.asking))
        Task { answered(question, waits: false) }
    }

    private func untold(_ ask: LeaveAsk) -> Set<LeaveLoss> { texts(ask.serverId).subtracting(told) }

    private func next(_ next: LeaveAsk) -> Int {
        ask = next
        number += 1
        return number
    }

    private func askCore(_ asking: LeaveAsk) {
        let question = next(asking)
        // Beside each other: the call cannot be stopped.
        Task { await answer(asking.serverId, to: question) }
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
        let lost = untold(ask).union(waits ? [.password] : [])
        // The removal's own question tells of the texts, where that is still to come.
        if waits || !lost.isEmpty && (ask.leave == .signOut || decided) {
            told.formUnion(lost)
            self.ask = ask.at(.warning, lost)
        } else {
            proceed(ask)
        }
    }

    private func proceed(_ ask: LeaveAsk) {
        if ask.leave == .remove, !decided {
            let lost = untold(ask)
            told.formUnion(lost)
            self.ask = ask.at(.confirm, lost)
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
