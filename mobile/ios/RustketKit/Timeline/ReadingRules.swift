import Foundation
import RustketCore

public enum VisibleRows {
    /// The lines of the messages that are really on screen: at least half of a row lies in the free area, or, of
    /// a row that is higher than half that area, as much as half the area.
    static func of(_ standing: TimelineStanding) -> [TimelineLine] {
        standing.lines.filter { $0.line.isMessage && isSeen(top: $0.top, bottom: $0.bottom, in: standing.free) }
            .map(\.line)
    }

    static func isSeen(top: CGFloat, bottom: CGFloat, in free: ClosedRange<CGFloat>) -> Bool {
        let area = free.upperBound - free.lowerBound
        let height = bottom - top
        let inside = min(free.upperBound, bottom) - max(free.lowerBound, top)
        guard area > 0, height > 0, inside > 0 else { return false }
        return inside * 2 >= height || height * 2 > area && inside * 2 >= min(height, area)
    }
}

/// The bar above the messages of a room with unread ones.
public struct UnreadBar: Equatable, Sendable, Unprinted {
    /// Nil: how many is not known.
    let count: Int64?
    /// "Jump to the first unread" can be offered.
    public let canJump: Bool

    public var title: LocalizedText {
        count.map { L10n.room_timeline_unread_count(count: $0) } ?? L10n.room_timeline_unread
    }

    /// The one line it shows: a count is worth saying; without one, where a tap goes.
    public var words: LocalizedText { canJump && count == nil ? L10n.room_timeline_jump_first_unread : title }

    /// What a tap on `words` does, where they do not say it themselves.
    public var jumpLabel: LocalizedText? { canJump && count != nil ? L10n.room_timeline_jump_first_unread : nil }
}

enum UnreadBarRules {
    /// What the bar goes by, but for the room's row.
    struct Facts: Equatable, Sendable, Unprinted {
        var reading: RoomReading
        var hasFirst: Bool
        var isVisible: Bool
        var loadingBefore: Bool
        var firstPageLoaded: Bool
        var savedRows: Bool
        /// The first unread message is newer than all on screen: the button to the newest counts it.
        var firstBelow: Bool
        /// It is on screen: a moment later the core says that nothing waits.
        var firstShown: Bool
        /// The short wait has lasted, or the bar stood there when it began.
        var waitedLong: Bool
    }

    /// `kind` and `count`: of the room's row; nil without one.
    static func bar(kind: RoomKind?, count: UInt64, _ facts: Facts) -> UnreadBar? {
        guard facts.isVisible, !facts.savedRows, !facts.loadingBefore || facts.firstPageLoaded, shows(facts) else {
            return nil
        }
        // Elsewhere the server counts only the mentions.
        let isCounted = [.direct, .groupDirect, .omnichannel].contains(kind)
        return UnreadBar(
            count: isCounted && count > 0 ? Int64(clamping: count) : nil,
            canJump: facts.hasFirst || facts.reading == .olderMessages)
    }

    /// While the way that a tap began goes on the bar stays as it was then, whatever the core says meanwhile, or it
    /// goes. `atTap`: nil when there is no way.
    static func shown(_ now: UnreadBar?, atTap: UnreadBar?) -> UnreadBar? { now == nil ? nil : atTap ?? now }

    private static func shows(_ facts: Facts) -> Bool {
        let isElsewhere = !facts.firstBelow && !facts.firstShown
        switch facts.reading {
        case .notWaiting: return false
        case .olderMessages: return true
        case .firstUnread: return isElsewhere
        case .catchingUp, .askingServer: return facts.waitedLong && isElsewhere
        }
    }

    /// How long a wait that is short as a rule lasts before the bar comes for it; nil: it is none. For
    /// `askingServer` longer than the core waits before it asks: the answer may be that nothing is unread.
    static func wait(_ reading: RoomReading) -> Duration? {
        switch reading {
        case .catchingUp: return .seconds(1)
        case .askingServer: return .seconds(4)
        case .notWaiting, .firstUnread, .olderMessages: return nil
        }
    }
}

enum JumpRules {
    enum Step: Equatable, Sendable, Unprinted {
        case scroll(to: String)
        case loadOlder
        /// Nothing older can be loaded and no loaded message is named.
        case oldest
    }

    /// What a page can change of a timeline.
    struct Place: Equatable, Sendable, Unprinted {
        private let epoch: UInt64
        private let oldest: String?
        private let hasMore: Bool
        private let reading: RoomReading
        private let first: String?

        init(_ timeline: TimelineSnapshot) {
            epoch = timeline.epoch
            oldest = timeline.rows.first?.id
            hasMore = timeline.hasMoreBefore
            reading = timeline.reading
            first = timeline.firstUnreadId
        }
    }

    static let mostPages = 40
    static let mostWaits = 3

    /// To the first unread message, never to the divider: that one also stands above a message read long ago.
    static func next(_ timeline: TimelineSnapshot) -> Step {
        if timeline.reading == .olderMessages, timeline.hasMoreBefore { return .loadOlder }
        if let first = timeline.firstUnreadId, timeline.rows.contains(where: { $0.id == first }) {
            return .scroll(to: first)
        }
        return .oldest
    }

    /// Before a page is asked for again that the server refused as too much at once.
    static func rest(_ retryAfterMs: UInt64?) -> Duration { .milliseconds(min(retryAfterMs ?? 10_000, 15_000)) }
}

public enum RevealPlace {
    /// Where the top of a row goes that the list jumps to, from the free area's upper edge: a quarter of the area
    /// stays above it, the divider above it at least, and less where the row would not fit.
    public static func top(area: CGFloat, row: CGFloat, divider: CGFloat = 0) -> CGFloat {
        max(0, min(max(area / 4, divider), area - row))
    }

    /// Whether the newest message, `row` high, is seen where the list shows the lines below it, `below` high, to their
    /// end. Else fewer of them are shown, or none.
    public static func showsNewestAtEnd(area: CGFloat, row: CGFloat, below: CGFloat) -> Bool {
        // The list can stand so far from its end: in doubt the message's end.
        let bottom = area - below - TimelineAnchor.nearEnd
        return VisibleRows.isSeen(top: bottom - row, bottom: bottom, in: 0...max(0, area))
    }
}

/// A drawn line that the list went to or is to go to: where its top stands, how high it is, and the divider above it.
public struct RevealedLine {
    let top: CGFloat
    let row: CGFloat
    let divider: CGFloat

    public init(top: CGFloat, row: CGFloat, divider: CGFloat = 0) {
        (self.top, self.row, self.divider) = (top, row, divider)
    }

    /// The whole line is on screen, and the one above it if it belongs to it.
    public func isWhole(in free: ClosedRange<CGFloat>) -> Bool {
        top - divider >= free.lowerBound - 0.5 && top + row <= free.upperBound + 0.5
    }

    /// Where its top goes when the free area is another one: no farther than it takes to show the whole row, with the
    /// divider above it where both fit. None where nothing has to move, or the row does not fit.
    public func again(in free: ClosedRange<CGFloat>) -> CGFloat? {
        let lowest = free.upperBound - row
        guard lowest >= free.lowerBound else { return nil }
        let place = min(max(top, free.lowerBound + divider), lowest)
        return abs(place - top) > 0.5 ? place : nil
    }
}

public enum FollowRules {
    /// Whether the newest message, whose line is `newest`, is seen, and to its end, whoever moves the list. Below it
    /// can stand a last line that is higher than the screen.
    static func showsNewest(_ standing: TimelineStanding, newest: String?) -> Bool {
        guard let newest else { return true }
        guard let line = standing.lines.last(where: { $0.line.id == newest }) else { return false }
        return line.bottom <= standing.free.upperBound + TimelineAnchor.nearEnd
            && VisibleRows.isSeen(top: line.top, bottom: line.bottom, in: standing.free)
    }

    /// Whether a list that nobody moves goes on showing its newest message, whatever comes or grows: it ends where the
    /// free area does, also while nothing is free and nobody sees it, or it is seen and a line below it with which the
    /// list can end (`isAtBottom`) ends there.
    public static func follows(
        top: CGFloat, bottom: CGFloat, in free: ClosedRange<CGFloat>, isAtBottom: Bool
    ) -> Bool {
        let below = bottom - free.upperBound
        return below <= TimelineAnchor.nearEnd
            && (below > -1 || isAtBottom && VisibleRows.isSeen(top: top, bottom: bottom, in: free))
    }
}

/// How many messages of others wait below what the person had seen.
struct BelowCounter: Unprinted {
    /// The id of the newest message when it was last seen to its end.
    var seen: String?

    func count(_ rows: [MessageRow]) -> Int {
        guard let seen, let at = rows.lastIndex(where: { $0.id == seen }) else { return 0 }
        return rows[(at + 1)...].count(where: ArrivalsSaid.isArrival)
    }
}

/// How many messages of others have come since that was last said. The first timeline with its page only sets the
/// mark; older pages never count.
struct ArrivalsSaid: Unprinted {
    typealias Time = ContinuousClock.Instant

    private static let pause = Duration.seconds(5)

    /// The newest message that was counted; nil: there was none.
    private var mark: String?
    private var hasStarted = false
    /// The room was empty: whatever comes is new.
    private var wasEmpty = false
    private var due = 0
    private var saidAt: Time?

    static func isArrival(_ row: MessageRow) -> Bool { !row.author.isMe && row.delivery == .sent }

    mutating func seen(_ timeline: TimelineSnapshot) {
        guard !timeline.savedRows, timeline.firstPageLoaded else { return }
        let rows = timeline.rows
        var from = rows.endIndex
        if let mark {
            // Of a deleted one nothing tells what came after it.
            from = rows.lastIndex { $0.id == mark }.map { $0 + 1 } ?? rows.endIndex
        } else if wasEmpty {
            from = 0
        }
        if hasStarted { due += rows[from...].count(where: Self.isArrival) }
        hasStarted = true
        mark = rows.last { $0.delivery == .sent }?.id
        wasEmpty = mark == nil && !timeline.hasMoreBefore
    }

    /// When what is due may be said; nil: nothing is.
    func next(_ now: Time) -> Time? {
        guard due > 0 else { return nil }
        return max(now, saidAt.map { $0 + Self.pause } ?? now)
    }

    /// The number to be said now.
    mutating func take(_ now: Time) -> Int {
        saidAt = now
        defer { due = 0 }
        return due
    }
}
