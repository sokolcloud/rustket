import Observation
import RustketCore

/// What lies over the page on top of an account and is about a person: never more than one.
public enum PersonOver: Sendable, Unprinted {
    case card(CardModel)
    case report(ReportModel)

    /// Another one each time.
    @MainActor public var number: Int {
        switch self {
        case .card(let card): return card.number
        case .report(let report): return report.number
        }
    }
}

/// The room in which something about a person was opened.
@MainActor
struct PersonRoom: Unprinted {
    /// The page, of the room or of a thread.
    let chat: Chat
    /// Nil: it has none.
    let name: String?
    /// The main room of a team.
    let isTeam: Bool
    private(set) weak var model: RoomModel?

    var rid: String { chat.rid }

    init(_ room: RoomModel) {
        chat = room.chat
        model = room
        let header = room.newest?.header ?? room.header
        name = header.flatMap { FieldRules.trimmed($0.name).isEmpty ? nil : $0.name }
        if case .team? = header?.kind { isTeam = true } else { isTeam = false }
    }
}

/// The card of a person and the sheet of a report, of one account. The page that they lie over takes them along; what
/// was asked for in them goes on.
@MainActor
@Observable
public final class People {
    /// The room's name stands before the sentence where that is not on top. Nil: of no room.
    typealias Tell = @MainActor (LocalizedText, PersonRoom?) -> Void

    public private(set) var over: PersonOver? {
        didSet {
            switch oldValue {
            case .card(let old)?: if old !== card { old.close() }
            case .report(let old)?: if old !== report { old.close() }
            case nil: break
            }
        }
    }
    public var card: CardModel? { if case .card(let card)? = over { card } else { nil } }
    public var report: ReportModel? { if case .report(let report)? = over { report } else { nil } }

    @ObservationIgnored let calls: PersonCalls
    @ObservationIgnored private let clock: ModelClock
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var numbers = 0
    /// Of what has ended when its card or sheet was gone, and of each report that was sent.
    @ObservationIgnored var tell: Tell = { _, _ in }

    init(calls: PersonCalls, clock: ModelClock, log: @escaping @Sendable (String) -> Void) {
        self.calls = calls
        self.clock = clock
        self.log = log
    }

    /// In place of what was there, but for a report that is on its way.
    func openCard(_ who: UserRef, in room: RoomModel?) {
        guard mayOpen else { return }
        numbers += 1
        over = .card(
            CardModel(
                numbers, who, in: room.map(PersonRoom.init), calls: calls, clock: clock,
                tell: { [weak self] in self?.tell($0, $1) }, log: log))
    }

    func openReport(_ about: ReportAbout, in room: PersonRoom?) {
        guard mayOpen else { return }
        numbers += 1
        let number = numbers
        over = .report(
            ReportModel(
                number, about, in: room, calls: calls,
                onSent: { [weak self] in self?.closeOver(number) },
                tell: { [weak self] in self?.tell($0, $1) }, log: log))
    }

    private var mayOpen: Bool { calls.isFree && report?.isSending != true }

    /// The person closes it. Not a report that is on its way.
    public func dismiss(_ number: Int) {
        if report?.isSending != true { closeOver(number) }
    }

    /// Something else has taken it away. `number`: only this one.
    func closeOver(_ number: Int? = nil) {
        guard let over, number == nil || over.number == number else { return }
        self.over = nil
    }

    // As `MessageChanges` has them. The calls are held first: what a card tells when it closes has the same end as what
    // ends then.

    func hold() {
        calls.hold()
        closeOver()
    }

    func release() { calls.release() }

    func drop() {
        hold()
        calls.drop()
    }

    func close() {
        hold()
        calls.close()
        tell = { _, _ in }
    }
}

extension People: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
