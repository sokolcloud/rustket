import Foundation

#if canImport(CoreGraphics)
    import CoreGraphics
#endif

/// A line of a room's timeline, as far as its place is concerned: a message, or a day, a divider between two.
public struct TimelineLine: Equatable, Sendable, Unprinted {
    public let id: String
    /// Of what the line shows.
    public let revision: UInt64
    /// What else gives it another height: an open spoiler, a collapsed author.
    public let look: Int
    public let atMs: Int64
    public let isMessage: Bool
    /// The author's name stands above the text.
    public let startsGroup: Bool

    public init(
        id: String, revision: UInt64 = 0, look: Int = 0, atMs: Int64, isMessage: Bool = true, startsGroup: Bool = false
    ) {
        self.id = id
        self.revision = revision
        self.look = look
        self.atMs = atMs
        self.isMessage = isMessage
        self.startsGroup = startsGroup
    }

    fileprivate func isAsHigh(as other: TimelineLine) -> Bool {
        revision == other.revision && look == other.look && startsGroup == other.startsGroup
    }
}

/// The heights of a timeline's lines and where each line begins. A height that nobody has measured yet is the
/// line's last one, or an estimate.
public struct HeightTable: Sendable, Unprinted {
    /// What all heights depend on.
    public struct Space: Hashable, Sendable {
        /// In pixels.
        public let width: Int
        /// With the weight of the letters.
        public let textSize: String

        public init(width: Int, textSize: String) {
            self.width = width
            self.textSize = textSize
        }
    }

    private struct Height {
        var value: CGFloat
        var isMeasured: Bool
    }

    public private(set) var lines: [TimelineLine] = []
    public private(set) var space: Space?
    private let estimate: CGFloat
    private var heights: [Height] = []
    private var places: [String: Int] = [:]
    /// Where the lines begin, and behind them the end; right up to `sound`.
    private var tops: [CGFloat] = [0]
    private var sound = 0

    public init(estimate: CGFloat) {
        self.estimate = estimate
    }

    /// The ids must differ from each other. What is known of a line that stays is kept.
    public mutating func show(_ new: [TimelineLine]) {
        heights = new.map { line in
            guard let old = places[line.id] else { return Height(value: estimate, isMeasured: false) }
            let height = heights[old]
            return Height(value: height.value, isMeasured: height.isMeasured && line.isAsHigh(as: lines[old]))
        }
        lines = new
        places = Dictionary(new.enumerated().map { ($1.id, $0) }) { first, _ in first }
        tops = Array(repeating: 0, count: new.count + 1)
        sound = 0
    }

    /// Another width or text size: every line has to be measured again.
    public mutating func fit(_ new: Space) {
        guard new != space else { return }
        space = new
        for index in heights.indices { heights[index].isMeasured = false }
    }

    public mutating func measured(_ index: Int, _ height: CGFloat) {
        if heights[index].value != height { sound = min(sound, index) }
        heights[index] = Height(value: height, isMeasured: true)
    }

    public func index(of id: String) -> Int? { places[id] }

    public func height(_ index: Int) -> CGFloat { heights[index].value }

    public func isMeasured(_ index: Int) -> Bool { heights[index].isMeasured }

    /// Of the line, or for the number of lines the end of the last one.
    public mutating func top(_ index: Int) -> CGFloat {
        while sound < index {
            tops[sound + 1] = tops[sound] + heights[sound].value
            sound += 1
        }
        return tops[index]
    }

    public var end: CGFloat { mutating get { top(lines.count) } }

    /// The lines of which something lies between the two places.
    public mutating func lines(from upper: CGFloat, to lower: CGFloat) -> Range<Int> {
        guard !lines.isEmpty, lower > upper, end > upper else { return 0..<0 }
        // The first line that ends below `upper`.
        var low = 0
        var high = lines.count
        while low < high {
            let middle = (low + high) / 2
            if tops[middle + 1] > upper { high = middle } else { low = middle + 1 }
        }
        var last = low
        while last < lines.count, tops[last] < lower { last += 1 }
        return low..<max(low, last)
    }
}
