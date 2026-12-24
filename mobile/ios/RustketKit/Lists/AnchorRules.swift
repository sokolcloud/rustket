import Foundation

#if canImport(CoreGraphics)
    // Without it the optimizer of Swift 6.4 crashes in the release build of whoever calls `offset`.
    import CoreGraphics
#endif

/// A line on screen, its edges measured from the top of what is really seen, below the bar and the
/// strip: a line half behind them has a negative top.
public struct SeenLine: Equatable, Sendable, Unprinted {
    public let id: String
    public let top: CGFloat
    public let bottom: CGFloat

    public init(id: String, top: CGFloat, bottom: CGFloat) {
        self.id = id
        self.top = top
        self.bottom = bottom
    }
}

public enum LineEdge: Hashable, Sendable { case top, bottom }

/// What stays in its place when a list's lines change.
public enum ListAnchor: Equatable, Sendable, Unprinted {
    /// The very top of the list, whatever line stands there.
    case top
    /// The line's edge stays at `at`, measured as in `SeenLine`.
    case line(id: String, edge: LineEdge, at: CGFloat)
}

/// The heights that say how far a list can be scrolled.
public struct ScrollRoom: Equatable, Sendable {
    public let content: CGFloat
    /// Of the list itself, with what the insets cover.
    public let list: CGFloat
    public let topInset: CGFloat
    public let bottomInset: CGFloat

    public init(content: CGFloat, list: CGFloat, topInset: CGFloat, bottomInset: CGFloat) {
        self.content = content
        self.list = list
        self.topInset = topInset
        self.bottomInset = bottomInset
    }

    fileprivate var top: CGFloat { -topInset }

    /// The offset at which the content's end is seen.
    var bottom: CGFloat { max(top, content + bottomInset - list) }

    /// Content shorter than the list stands at the top. Pulled past its end the list may stay past it.
    fileprivate func clamp(_ offset: CGFloat, pull: CGFloat = 0) -> CGFloat {
        max(top, pull > 0 ? offset : min(offset, content + bottomInset - list))
    }

    /// The same, but a list that was pulled past an end, whichever, may stay past it.
    func clamp(_ offset: CGFloat, bothPulls pull: CGFloat) -> CGFloat {
        pull < 0 ? min(offset, bottom) : clamp(offset, pull: pull)
    }
}

/// Keeps the place of a list whose lines change without an animation. Offsets are content offsets: at
/// the very top the offset is the top inset below zero.
public enum AnchorRules {
    /// `old` and `new` are the ids of all lines before and after, `seen` those on screen from top to
    /// bottom before the change.
    public static func anchor(old: [String], new: [String], seen: [SeenLine], atTop: Bool) -> ListAnchor {
        // A line wholly behind the bar is not seen; the rest that rounding leaves of it neither.
        let seen = seen.filter { $0.bottom >= tolerance }
        guard !atTop, let first = seen.first.flatMap({ line in old.firstIndex(of: line.id) }) else { return .top }
        let staying = staying(old, new)
        let ids = Set(staying.map { old[$0] })
        if let line = seen.first(where: { ids.contains($0.id) }) {
            // When a line grows that is cut by the top edge, what is below it stays.
            return line.top < 0
                ? .line(id: line.id, edge: .bottom, at: line.bottom) : .line(id: line.id, edge: .top, at: line.top)
        }
        guard let next = staying.first(where: { $0 > first }) ?? staying.last(where: { $0 < first }) else {
            return .top
        }
        return .line(id: old[next], edge: .top, at: 0)
    }

    /// The places in `old` of the lines that did not move, in their order: the most lines that stand in the
    /// same order in both. (`difference(from:)` finds them too, but takes a tenth of a second when a filter
    /// leaves few of 5000 lines.) A line whose id is in a list twice is not among them: it could not be told
    /// from the other.
    private static func staying(_ old: [String], _ new: [String]) -> [Int] {
        let doubled = doubled(old).union(doubled(new))
        var places: [String: Int] = [:]
        for (place, id) in old.enumerated() where !doubled.contains(id) { places[id] = place }
        // The longest rising row among the old places in their new order: `ends[n]` is the smallest place
        // that ends one of n + 1 places, `before` the one before it there.
        var ends: [Int] = []
        var before: [Int: Int] = [:]
        for id in new {
            guard let place = places[id] else { continue }
            var low = 0
            var high = ends.count
            while low < high {
                let middle = (low + high) / 2
                if ends[middle] < place { low = middle + 1 } else { high = middle }
            }
            if low > 0 { before[place] = ends[low - 1] }
            if low == ends.count { ends.append(place) } else { ends[low] = place }
        }
        var staying: [Int] = []
        var next = ends.last
        while let place = next {
            staying.append(place)
            next = before[place]
        }
        return staying.reversed()
    }

    private static func doubled(_ ids: [String]) -> Set<String> {
        var seen: Set<String> = []
        return Set(ids.filter { !seen.insert($0).inserted })
    }

    /// How far a finger has pulled the list past an end: negative past the top, zero between the ends.
    public static func pull(_ offset: CGFloat, in room: ScrollRoom) -> CGFloat { offset - room.clamp(offset) }

    /// Where to scroll so that the anchor is where it was, as far as the list can be scrolled. `line`:
    /// the anchor's line in the content after the change; without one the list goes to its top. A list that was
    /// pulled past an end before the change stays pulled: it goes back when the finger lets go.
    public static func offset(
        _ anchor: ListAnchor, line: CGRect?, in room: ScrollRoom, pull: CGFloat = 0
    ) -> CGFloat {
        guard case .line(_, let edge, let at) = anchor, let line else { return room.top + min(0, pull) }
        let place = edge == .top ? line.origin.y : line.origin.y + line.size.height
        return room.clamp(place - at - room.topInset, pull: pull)
    }

    /// Where to scroll when only the top inset changes, from `oldTopInset` to the room's: at the very top
    /// the first line comes along and is not hidden, elsewhere nothing moves.
    public static func offset(
        _ offset: CGFloat, oldTopInset: CGFloat, in room: ScrollRoom, pull: CGFloat = 0
    ) -> CGFloat {
        isAtTop(offset, topInset: oldTopInset) ? room.top + min(0, pull) : room.clamp(offset, pull: pull)
    }

    public static func isAtTop(_ offset: CGFloat, topInset: CGFloat) -> Bool {
        offset + topInset < tolerance
    }

    /// Offsets are rounded to the screen's pixels.
    private static let tolerance: CGFloat = 0.5
}
