import Observation
import RustketCore

/// Something that can be done to the person of a card.
public struct CardOffer: Equatable, Sendable, Unprinted {
    public let action: MemberAction
    public let label: LocalizedText
    public let isDestructive: Bool
}

/// What is asked before something is done to a person.
public struct CardQuestion: Equatable, Sendable, Unprinted {
    /// Another one for each question of a card.
    public let number: Int
    public let offer: CardOffer
    public let text: LocalizedText
}

/// How the last thing that was done to the person has ended.
public struct CardLine: Equatable, Sendable, Unprinted {
    public let text: LocalizedText
    public let isError: Bool
}

/// The card of a person, read when it opens, at "Retry" and after what was done to them: nothing follows by itself.
@MainActor
@Observable
public final class CardModel: Identifiable {
    /// Tells by ear, in one go.
    public typealias Say = @MainActor ([TextLabel]) -> Void

    public let number: Int
    /// Nil: it is being read, or `failure` stands there.
    public private(set) var person: PersonCard?
    /// Also anew, below the person as they were.
    public private(set) var isReading = false
    public private(set) var failure: CardFailure?
    /// A ring stands at it.
    public private(set) var underWay: MemberAction?
    /// Stands above what can be done to the person.
    public private(set) var said: CardLine?
    /// Beside the card, which takes it along.
    public private(set) var question: CardQuestion?
    /// The server wants no question for a while.
    private var isLimited = false
    private var isGone = false

    @ObservationIgnored private let who: UserRef
    @ObservationIgnored private let room: PersonRoom?
    @ObservationIgnored private let clock: ModelClock
    @ObservationIgnored private let tell: People.Tell
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed.
    @ObservationIgnored private var calls: PersonCalls?
    @ObservationIgnored private var limit: Task<Void, Never>?
    @ObservationIgnored private var questions = 0
    @ObservationIgnored private var say: Say?
    /// What has come before anybody could be told.
    @ObservationIgnored private var unsaid: [TextLabel] = []

    /// What is said instead once the card shows `action` as done.
    private struct Awaited {
        let action: MemberAction
        let line: LocalizedText
        /// That nobody knows was told by ear.
        var isHeard = false
    }

    @ObservationIgnored private var awaited: Awaited?

    init(
        _ number: Int, _ who: UserRef, in room: PersonRoom?, calls: PersonCalls, clock: ModelClock,
        tell: @escaping People.Tell, log: @escaping @Sendable (String) -> Void
    ) {
        self.number = number
        self.who = who
        self.room = room
        self.calls = calls
        self.clock = clock
        self.tell = tell
        self.log = log
        read()
    }

    /// In their order. Those of `actions` are `offers`.
    public var rows: [CardRow] { person.map { CardRules.rows($0.core, offers: !offers.isEmpty) } ?? [] }

    public var offers: [CardOffer] { actions.map(offer) }

    private var actions: [MemberAction] {
        person.map { MemberRules.offered($0.core, hasRoom: room != nil, isGone: isGone) } ?? []
    }

    private func offer(_ action: MemberAction) -> CardOffer {
        CardOffer(
            action: action, label: MemberRules.label(action, inTeam: room?.isTeam == true),
            isDestructive: MemberRules.isDestructive(action))
    }

    /// Whether what can be done to the person takes a tap: one at a time, and only by a card that is up to date.
    public var takesTap: Bool { calls != nil && person != nil && underWay == nil && !isReading }

    /// "Retry" takes a tap.
    public var mayRetry: Bool { calls != nil && failure?.offersRetry == true && !isLimited }

    public func retry() { if mayRetry { read() } }

    /// The sheet is on screen: from now on `say` tells what comes, and what has come.
    public func seen(_ say: @escaping Say) {
        guard self.say == nil, calls != nil else { return }
        self.say = say
        hear([])
    }

    private func hear(_ words: [TextLabel]) {
        let all = unsaid + words
        unsaid = []
        guard !all.isEmpty else { return }
        if let say { say(all) } else { unsaid = all }
    }

    // What is done to the person

    /// A tap: some ask first.
    public func choose(_ action: MemberAction) {
        guard takesTap, let person, actions.contains(action) else { return }
        guard let text = MemberRules.question(action, person.core, user: person.name, room: room?.name) else {
            return run(action)
        }
        questions += 1
        question = CardQuestion(number: questions, offer: offer(action), text: text)
    }

    /// `yes`: the answer to the question of this number, once.
    public func answer(_ number: Int, yes: Bool) {
        guard let question, question.number == number else { return }
        self.question = nil
        if yes { run(question.offer.action) }
    }

    private func run(_ action: MemberAction) {
        guard takesTap, let calls, let person, actions.contains(action) else { return }
        underWay = action
        said = nil
        awaited = nil
        question = nil
        let (card, name, rid) = (person.core, person.name, room?.rid)
        if MemberRules.isOfAccount(card), MemberRules.opposite(action) != nil {
            calls.ask { account in
                try await account.blockPerson(card.userId, username: card.username, in: rid, block: action == .block)
            } ended: { [self] end in
                switch end {
                case .success(let outcome):
                    if let failed = outcome.failed { log("block ended half-way: \(ErrorName.of(failed))") }
                    ended(action, MemberRules.end(ofBlock: action, name, outcome))
                case .failure(let error): ended(action, MemberRules.end(ofBlock: action, name, error: error), error)
                }
            }
            return
        }
        let handle = room?.model?.calls
        calls.ask(in: handle) { _ in
            guard let handle else { throw FfiError.UnknownRoom }
            try await handle.memberAction(card.userId, username: card.username, action)
        } ended: { [self] end in
            if case .failure(let error) = end { return ended(action, MemberRules.end(action, name, error), error) }
            ended(action, MemberRules.end(action, name, nil))
        }
    }

    private func ended(_ action: MemberAction, _ end: PersonEnd, _ error: (any Error)? = nil) {
        if let error { log("member action not done: \(ErrorName.of(error))") }
        guard calls != nil else {
            if end.isError || end.isTold { tell(end.line, room) }
            return
        }
        underWay = nil
        said = CardLine(text: end.line, isError: end.isError)
        if end.isGone { isGone = true }
        // Which of the two it is only the card can say.
        if end.shown == nil { hear([.localized(text: end.line)]) }
        awaited = end.shown.map { Awaited(action: action, line: $0) }
        if end.readsAgain { read() }
    }

    // Reading

    /// Never while one is on its way: until then the card takes no tap.
    private func read() {
        guard let calls else { return }
        isReading = true
        failure = nil
        Task { [weak self, who, rid = room?.rid] in
            let answer: Result<UserCard, any Error>
            do {
                answer = .success(try await calls.card(who, in: rid))
            } catch {
                answer = .failure(error)
            }
            self?.came(answer)
        }
    }

    private func came(_ answer: Result<UserCard, any Error>) {
        guard calls != nil else { return }
        isReading = false
        switch answer {
        case .success(let card):
            let isFirst = person == nil
            let next = PersonCard(core: card)
            person = next
            if let awaited { shows(awaited) }
            if isFirst { hear([.verbatim(text: next.name)]) }
        case .failure(let error):
            log("card not read: \(ErrorName.of(error))")
            person = nil
            let next = CardRules.failure(error)
            failure = next
            if awaited?.isHeard == false { hearSaid() }
            awaited?.isHeard = true
            hear([.localized(text: next.text)])
            guard case .rateLimited(let wait?)? = (error as? FfiError)?.info().kind else { return }
            waits(wait)
        }
    }

    /// The card as it is now says which of the two it was.
    private func shows(_ awaited: Awaited) {
        self.awaited = nil
        let isDone = MemberRules.opposite(awaited.action).map(actions.contains) ?? false
        if isDone { said = CardLine(text: awaited.line, isError: false) }
        if isDone || !awaited.isHeard { hearSaid() }
    }

    private func hearSaid() { if let said { hear([.localized(text: said.text)]) } }

    private func waits(_ ms: UInt64) {
        isLimited = true
        let until = clock.now() + .milliseconds(Int64(clamping: ms))
        limit = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            if !Task.isCancelled { self?.isLimited = false }
        }
    }

    /// It is gone from the screen. What was asked for goes on, and only a failure of it is told then, as is one that
    /// waited to be heard until the card had been read.
    func close() {
        if let calls, let said, awaited?.isHeard == false { calls.tells { [tell, room] in tell(said.text, room) } }
        awaited = nil
        calls = nil
        limit?.cancel()
        question = nil
        say = nil
        unsaid = []
    }

    /// Of the account, for `ReportModel` and "Message"; nil once closed.
    var core: UserCard? { calls == nil ? nil : person?.core }

    /// Where it was opened.
    var place: PersonRoom? { room }
}

extension CardModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
