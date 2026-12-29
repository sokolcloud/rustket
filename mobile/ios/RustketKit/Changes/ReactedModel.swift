import Observation
import RustketCore

/// One reaction with the people who gave it.
public struct ReactedGroup: Equatable, Sendable, Unprinted {
    public struct Person: Equatable, Sendable, Unprinted {
        public let name: String
        public let username: String
        public let avatarUrl: String
    }

    public let chip: ReactionChip
    public let count: Int
    /// As the server lists them: one can be there twice.
    public let people: [Person]
    /// Those that are not listed.
    public let morePeople: Int

    init(_ users: ReactionUsers) {
        chip = ReactionChip(
            key: users.key, emoji: users.emoji, isCustom: users.imageUrl != nil, count: String(users.count),
            isMine: users.mine)
        count = Int(users.count)
        people = users.users.map { Person(name: $0.name, username: $0.username, avatarUrl: $0.avatarUrl) }
        morePeople = Int(users.moreUsers)
    }
}

/// Who reacted to a message: a copy, taken anew whenever the message is another one.
@MainActor
@Observable
public final class ReactedModel: Identifiable {
    public enum Phase: Equatable, Sendable, Unprinted {
        case loading
        /// `more`: how many reactions are not listed.
        case ready([ReactedGroup], more: Int)
        case failed(LocalizedText)
    }

    public let message: String
    public private(set) var phase = Phase.loading

    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed.
    @ObservationIgnored private var calls: (any RoomCalls)?
    @ObservationIgnored private var revision: UInt64?
    /// Of the last question: an older answer counts no more.
    @ObservationIgnored private var number = 0

    init(
        _ row: (id: String, revision: UInt64?), calls: any RoomCalls, tracker: CallTracker,
        log: @escaping @Sendable (String) -> Void
    ) {
        (message, revision) = row
        self.calls = calls
        self.tracker = tracker
        self.log = log
        ask()
    }

    /// After a failure.
    public func retry() {
        guard case .failed = phase, calls != nil else { return }
        phase = .loading
        ask()
    }

    /// The message's row in a new timeline. What is shown stays until the answer.
    func take(revision next: UInt64) {
        guard next != revision else { return }
        revision = next
        ask()
    }

    func close() {
        number += 1
        calls = nil
    }

    private func ask() {
        guard let calls else { return }
        number += 1
        Task { [weak self, tracker, message, number] in
            do {
                let who = try await tracker.run { try await calls.whoReacted(message) }
                self?.show(.ready(who.reactions.map(ReactedGroup.init), more: Int(who.moreReactions)), number)
            } catch {
                self?.failed(error, send: calls.snapshot().header.send, number)
            }
        }
    }

    private func show(_ next: Phase, _ number: Int) {
        guard number == self.number else { return }
        if phase != next { phase = next }
    }

    private func failed(_ error: any Error, send: SendAvailability, _ number: Int) {
        guard number == self.number else { return }
        log("reactions not known: \(ErrorName.of(error))")
        // An older copy stays.
        if case .ready = phase { return }
        phase = .failed(ChangeFailure.why(error, send: send))
    }
}

extension ReactedModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
