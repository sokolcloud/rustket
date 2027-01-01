import Foundation
import RustketCore

/// What stands above the oldest message.
public enum TopState: Equatable, Sendable, Unprinted {
    case loading
    /// The sentence of the error; "Retry" belongs to it.
    case failed(LocalizedText)
    /// Older messages exist, or it is not known yet: nothing is said.
    case more
    /// The conversation begins here.
    case start

    var isFailed: Bool { if case .failed = self { true } else { false } }

    static func of(_ snapshot: TimelineSnapshot) -> TopState {
        if snapshot.loadingBefore { return .loading }
        if let error = snapshot.historyError { return .failed(Sentences.inRoom(error)) }
        return snapshot.hasMoreBefore ? .more : .start
    }
}

public enum DayLabel: Equatable, Sendable {
    case today
    case yesterday
    /// `hasYear`: it is not the current one.
    case date(Date, hasYear: Bool)

    /// `long` formats a date in the app's language, with its year or without.
    public func text(long: (Date, Bool) -> String) -> LocalizedText {
        switch self {
        case .today: L10n.room_timeline_today
        case .yesterday: L10n.room_timeline_yesterday
        case .date(let date, let hasYear): L10n.mobile_text(text: long(date, hasYear))
        }
    }

    fileprivate var look: Int {
        switch self {
        case .date(_, let hasYear): hasYear ? 0 : 3
        case .today: 1
        case .yesterday: 2
        }
    }
}

/// What a line of a room's timeline shows.
public enum TimelineItem: Equatable, Sendable, Unprinted {
    /// Above the oldest message. `offersOlder`: with "Load older messages", since the last page showed nothing.
    case top(TopState, offersOlder: Bool)
    /// The same of a thread, between its first message and the replies, under a line with their `count`. Nothing is
    /// said of a beginning.
    case replies(TopState, offersOlder: Bool, count: LocalizedText)
    /// In place of a thread's first message.
    case parent(ThreadParent)
    case day(DayLabel)
    /// "New messages", above the first one that was unread.
    case divider
    case message(RowValue)
}

/// The days of messages, each found once for the messages that follow each other in it.
struct DayRules {
    private let calendar: Calendar
    private let days: Days
    private let now: Date
    /// The phone's: its years are those that a date is written with.
    private var years: Calendar
    private var current: (range: Range<Date>, key: String)?

    init(zone: TimeZone, now: Date, years: Calendar = Calendar(identifier: .gregorian)) {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        self.calendar = calendar
        days = Days(zone)
        self.now = now
        self.years = years
        self.years.timeZone = zone
    }

    /// The day as "2026-12-21".
    mutating func key(_ at: Date) -> String {
        if let current, current.range.contains(at) { return current.key }
        let parts = calendar.dateComponents([.year, .month, .day], from: at)
        let key = [(parts.year, 4), (parts.month, 2), (parts.day, 2)].map { number, width in
            let digits = String(number ?? 0)
            return String(repeating: "0", count: max(0, width - digits.count)) + digits
        }.joined(separator: "-")
        current = calendar.dateInterval(of: .day, for: at).map { ($0.start..<max($0.start, $0.end), key) }
        return key
    }

    func label(_ at: Date) -> DayLabel {
        switch days.between(at, now) {
        case 0: .today
        case 1: .yesterday
        default: .date(at, hasYear: !years.isDate(at, equalTo: now, toGranularity: .year))
        }
    }

    /// The time comes from the server and may be any number: kept within the years 1970 to 9999.
    static func date(_ ms: Int64) -> Date {
        Date(timeIntervalSince1970: Double(min(max(ms, 0), 253_402_300_799_000)) / 1000)
    }
}

enum DividerRules {
    /// The message that the divider is drawn above. The core names none any more when the room is shown again
    /// with nothing new: the line stays where it was drawn in the same timeline.
    static func drawn(_ named: String?, before: String?, sameEpoch: Bool) -> String? {
        named ?? (sameEpoch ? before : nil)
    }
}

/// The lines of a timeline, oldest first, and what each shows.
struct TimelineLines: Sendable, Unprinted {
    static let top = "top"
    static let parent = "parent"
    static let empty = TimelineLines(lines: [], items: [:])

    /// The id of a message's line. No other line's id begins like it, whatever a server calls its messages.
    static func id(ofMessage id: String) -> String { "m:\(id)" }

    /// Of the line of a message.
    static func message(ofLine id: String) -> String { String(id.dropFirst(2)) }

    let lines: [TimelineLine]
    let items: [String: TimelineItem]
    /// The messages alone, for the reading.
    var loaded = LoadedRows.none

    /// The first line is the top's; what it shows is not known here. Of a thread its first message or what stands for it
    /// comes before that. `years`: the calendar of the dates. `values`: the rows by message id. `look`:
    /// of every line, another one when all of them look different. The core names no message twice;
    /// should it do so, the first stands.
    static func of(
        _ rows: [MessageRow], divider: String?, zone: TimeZone, now: Date,
        years: Calendar = Calendar(identifier: .gregorian), look: Int = 0, values: [String: RowValue],
        parent: MessageRow? = nil, instead: ThreadParent? = nil
    ) -> TimelineLines {
        var lines: [TimelineLine] = []
        lines.reserveCapacity(rows.count + 8)
        var items: [String: TimelineItem] = [:]
        items.reserveCapacity(rows.count + 8)
        if let parent, let value = values[parent.id] {
            let message = id(ofMessage: parent.id)
            lines.append(
                TimelineLine(id: message, revision: parent.revision, look: look, atMs: parent.tsMs, startsGroup: true))
            items[message] = .message(value)
        } else if instead != nil {
            lines.append(TimelineLine(id: Self.parent, look: look, atMs: rows.first?.tsMs ?? 0, isMessage: false))
        }
        lines.append(TimelineLine(id: top, look: look, atMs: rows.first?.tsMs ?? 0, isMessage: false))
        var days = DayRules(zone: zone, now: now, years: years)
        var previous: String?
        var times: [String: Int] = [:]
        for row in rows {
            let message = id(ofMessage: row.id)
            guard let value = values[row.id], items[message] == nil else { continue }
            var startsGroup = !row.followsPrevious
            let at = DayRules.date(row.tsMs)
            let day = days.key(at)
            if day != previous {
                // Messages out of order bring a day back: its line has an id of its own then.
                let nth = times[day, default: 0]
                times[day] = nth + 1
                previous = day
                let id = nth == 0 ? "d:\(day)" : "d:\(day)/\(nth)"
                let label = days.label(at)
                lines.append(TimelineLine(id: id, look: look + label.look, atMs: row.tsMs, isMessage: false))
                items[id] = .day(label)
                startsGroup = true
            }
            if row.id == divider {
                let id = "unread:\(row.id)"
                lines.append(TimelineLine(id: id, look: look, atMs: row.tsMs, isMessage: false))
                items[id] = .divider
                startsGroup = true
            }
            lines.append(
                TimelineLine(id: message, revision: row.revision, look: look, atMs: row.tsMs, startsGroup: startsGroup))
            items[message] = .message(value)
        }
        return TimelineLines(lines: lines, items: items)
    }
}

/// A room's timeline as the list draws it: a line never comes without what it shows.
public struct TimelineView: Sendable, Unprinted {
    static let empty = TimelineView(
        epoch: 0, number: 0, viewing: 0, lines: [], items: [:], top: (.more, false), tapped: nil)

    /// Another one: another timeline. Nothing kept of a line counts any more, and the list begins at its end.
    public let epoch: UInt64
    /// Grows with every change that the list has to take; 0 before the first.
    public let number: Int
    /// `TimelineSnapshot.viewing` of the timeline that these lines were made of. With another one the lines are another
    /// `TimelineView`, also when they look the same: the list has to tell of them once more.
    public let viewing: UInt64
    /// Oldest first; their ids differ from each other. The first is the top's, once there is any; of a thread the
    /// parent's can stand before it.
    public let lines: [TimelineLine]
    /// The line that a tap has opened with this change.
    public let tapped: String?
    private let items: [String: TimelineItem]
    private let top: (state: TopState, offersOlder: Bool)
    /// Of a thread how many replies it has.
    private let replies: LocalizedText?
    private let parent: ThreadParent?

    init(
        epoch: UInt64, number: Int, viewing: UInt64, lines: [TimelineLine], items: [String: TimelineItem],
        top: (state: TopState, offersOlder: Bool), replies: LocalizedText? = nil,
        parent: ThreadParent? = nil,
        tapped: String?
    ) {
        self.epoch = epoch
        self.number = number
        self.viewing = viewing
        self.lines = lines
        self.items = items
        self.top = top
        self.replies = replies
        self.parent = parent
        self.tapped = tapped
    }

    /// What the line of this id shows; nil: there is none.
    public func item(_ id: String) -> TimelineItem? {
        guard !lines.isEmpty else { return nil }
        switch id {
        case TimelineLines.top:
            return replies.map { .replies(top.state, offersOlder: top.offersOlder, count: $0) }
                ?? .top(top.state, offersOlder: top.offersOlder)
        case TimelineLines.parent: return parent.map(TimelineItem.parent)
        default: return items[id]
        }
    }

    /// Where the line of the top stands: older messages come in under it.
    public var topIndex: Int? { lines.prefix(2).firstIndex { $0.id == TimelineLines.top } }
}

extension TimelineLine {
    private static let spoilers = 1
    private static let anyway = 2
    private static let text = 4
    /// The lowest bits belong to the two taps above and to the text that waits, and to the name of a day.
    static func look(ofRows generation: Int) -> Int { generation << 3 }

    /// The spoilers of this message are open.
    public var opensSpoilers: Bool { isMessage && look & Self.spoilers != 0 }
    /// The message of an ignored or blocked author is shown.
    public var showsAnyway: Bool { isMessage && look & Self.anyway != 0 }

    /// A text of the person's waits in the thread that this message begins.
    public var hasThreadText: Bool { isMessage && look & Self.text != 0 }

    func opened(spoilers: Bool, anyway: Bool, text: Bool = false) -> TimelineLine {
        guard spoilers || anyway || text else { return self }
        let look = look | (spoilers ? Self.spoilers : 0) | (anyway ? Self.anyway : 0) | (text ? Self.text : 0)
        return TimelineLine(
            id: id, revision: revision, look: look, atMs: atMs, isMessage: isMessage, startsGroup: startsGroup)
    }
}

extension FilePlace {
    /// Of its message.
    public var line: String { TimelineLines.id(ofMessage: message) }
}
