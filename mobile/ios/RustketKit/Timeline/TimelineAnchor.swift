import Foundation

#if canImport(CoreGraphics)
    // As in `AnchorRules`.
    import CoreGraphics
#endif

/// What stays in its place when a timeline changes.
public enum TimelineHold: Equatable, Sendable, Unprinted {
    /// The end of the newest line, right above what covers the list's lower end.
    case bottom
    /// The line's edge stays at `at`, measured from the list's own upper edge.
    case line(id: String, edge: LineEdge, at: CGFloat)
}

/// How a timeline stands on screen. Places are measured from the list's own upper edge: a bar that comes over
/// the list moves nothing, it only covers.
public struct TimelineStanding: Sendable, Unprinted {
    public struct Line: Equatable, Sendable, Unprinted {
        public let line: TimelineLine
        public let top: CGFloat
        public let bottom: CGFloat

        public init(_ line: TimelineLine, top: CGFloat, bottom: CGFloat) {
            self.line = line
            self.top = top
            self.bottom = bottom
        }
    }

    /// From top to bottom, those of which something is on screen. Without a message among them also those down to
    /// the next one, or, where there is none, up to the last one.
    public let lines: [Line]
    /// Between what covers the list's upper end and what covers its lower one.
    public let free: ClosedRange<CGFloat>
    /// The newest line is wholly to be seen, and nobody moves the list.
    public let isAtBottom: Bool

    public init(lines: [Line], free: ClosedRange<CGFloat>, isAtBottom: Bool) {
        self.lines = lines
        self.free = free
        self.isAtBottom = isAtBottom
    }

    /// The topmost message that begins in the free area; when one fills it, that one. At large text only a day or
    /// the like may lie there: then the next message below. The first message of a thread only without a reply in
    /// sight: older ones come right under it, and would push down what one reads.
    public var anchor: Line? {
        var messages = lines.filter(\.line.isMessage)
        if let top = lines.first(where: { $0.line.id == TimelineLines.top }), let first = messages.first,
            first.top < top.top, messages.dropFirst().contains(where: isInSight)
        {
            messages.removeFirst()
        }
        let seen = messages.filter(isInSight)
        return seen.first { $0.top >= free.lowerBound - TimelineAnchor.tolerance } ?? seen.last
            ?? messages.first { $0.top >= free.upperBound }
    }

    /// The message that lies over the upper end of the free area: there one reads. None does: `anchor`.
    var reading: Line? {
        lines.first {
            $0.line.isMessage && $0.top < free.lowerBound - TimelineAnchor.tolerance
                && $0.bottom > free.lowerBound + TimelineAnchor.tolerance
        } ?? anchor
    }

    /// The first line of any kind of which something is left below the upper end.
    var topmost: Line? { lines.first { $0.bottom > free.lowerBound + TimelineAnchor.tolerance } }

    func isInSight(_ line: Line) -> Bool { line.bottom > free.lowerBound && line.top < free.upperBound }
}

public enum TimelineAnchor {
    /// Offsets are rounded to the screen's pixels.
    static let tolerance: CGFloat = 0.5
    /// So far from the end the newest line still counts as whole.
    public static let nearEnd: CGFloat = 2

    /// What stays while `standing` changes to the lines `new`. `tapped`: the line that a tap opens, whatever
    /// else is on screen. `resized`: all lines get other heights. If the first message that begins in sight stayed
    /// then, what is left of the line above it would go for good when that message has to move up for its new height.
    /// Nil: nothing was on screen that could stay.
    public static func hold(
        _ standing: TimelineStanding, new: [TimelineLine], tapped: String? = nil, resized: Bool = false
    ) -> TimelineHold? {
        if let tapped, let line = standing.lines.first(where: { $0.line.id == tapped }),
            new.contains(where: { $0.id == tapped })
        {
            return .line(id: tapped, edge: .top, at: line.top)
        }
        if standing.isAtBottom { return .bottom }
        if resized, let line = standing.topmost, !line.line.isMessage, isFollowed(line, standing, new) {
            return .line(id: line.line.id, edge: .top, at: line.top)
        }
        guard let anchor = resized ? standing.reading : standing.anchor else { return other(standing, new: new) }
        let wanted = Set(standing.lines.map(\.line.id))
        let staying = Dictionary(new.lazy.filter { wanted.contains($0.id) }.map { ($0.id, $0) }) { first, _ in first }
        // Below the anchor first, then above it.
        let messages = standing.lines.filter(\.line.isMessage)
        let below = messages.filter { $0.top >= anchor.top }
        let above = messages.filter { $0.top < anchor.top }.reversed()
        for old in below + above {
            guard let line = staying[old.line.id] else { continue }
            // The name above the text comes or goes with the page above: the text stays.
            return line.startsGroup == old.line.startsGroup
                ? .line(id: line.id, edge: .top, at: old.top) : .line(id: line.id, edge: .bottom, at: old.bottom)
        }
        let time = anchor.line.atMs
        if let next = new.first(where: { $0.isMessage && $0.atMs >= time }) {
            return .line(id: next.id, edge: .top, at: anchor.top)
        }
        return new.last(where: \.isMessage).map { .line(id: $0.id, edge: .bottom, at: anchor.top) }
    }

    /// The same line comes after it as before, and the same message. An older page can come in under a day and the top
    /// line: held by them it would push down what one reads.
    private static func isFollowed(
        _ old: TimelineStanding.Line, _ standing: TimelineStanding, _ new: [TimelineLine]
    ) -> Bool {
        guard let place = standing.lines.firstIndex(of: old), let now = new.firstIndex(where: { $0.id == old.line.id })
        else { return false }
        let (before, after) = (standing.lines[(place + 1)...].map(\.line), new[(now + 1)...])
        guard before.first?.id == after.first?.id else { return false }
        guard let message = before.first(where: \.isMessage) else { return true }
        return message.id == after.first(where: \.isMessage)?.id
    }

    /// Below the newest message, or without any message: what lies in the free area stays. When the first messages
    /// of all come the list shows its end.
    private static func other(_ standing: TimelineStanding, new: [TimelineLine]) -> TimelineHold? {
        guard standing.lines.contains(where: \.line.isMessage) || !new.contains(where: \.isMessage) else { return nil }
        let line = standing.lines.first { old in standing.isInSight(old) && new.contains { $0.id == old.line.id } }
        return line.map { .line(id: $0.line.id, edge: .top, at: $0.top) }
    }

    /// Where to scroll so that what is held is where it was, as far as the list can be scrolled. `line`: the held
    /// line in the content after the change. Without one the newest line is shown.
    public static func offset(
        _ hold: TimelineHold, line: CGRect?, in room: ScrollRoom, pull: CGFloat = 0
    ) -> CGFloat {
        guard case .line(_, let edge, let at) = hold, let line else { return room.bottom + max(0, pull) }
        let place = edge == .top ? line.origin.y : line.origin.y + line.size.height
        return room.clamp(place - at, bothPulls: pull)
    }

    /// What is held when the list got another size or its lines another height each: the line keeps its place in
    /// the free area as far as it fits there, and of a line that begins above it the same part is hidden.
    /// `from` and `to`: the line's height and the free area before and after.
    public static func hold(
        _ hold: TimelineHold, from: (height: CGFloat, free: ClosedRange<CGFloat>),
        to: (height: CGFloat, free: ClosedRange<CGFloat>)
    ) -> TimelineHold {
        guard case .line(let id, let edge, let at) = hold, from.height > 0 else { return hold }
        let top = (edge == .top ? at : at - from.height) - from.free.lowerBound
        let new: CGFloat
        if top < 0 {
            new = top / from.height * to.height
        } else {
            new = min(top, max(0, to.free.upperBound - to.free.lowerBound - to.height))
        }
        return .line(id: id, edge: .top, at: to.free.lowerBound + new)
    }

    public static func isAtBottom(_ offset: CGFloat, in room: ScrollRoom) -> Bool {
        offset >= room.bottom - nearEnd
    }

    /// Lines that are lower than the free area stand at its lower end: so much stays empty above them.
    public static func lead(_ lines: CGFloat, list: CGFloat, topInset: CGFloat, bottomInset: CGFloat) -> CGFloat {
        max(0, list - topInset - bottomInset - lines)
    }
}
