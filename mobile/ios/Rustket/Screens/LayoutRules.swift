import CoreGraphics

/// How a room's column is divided.
struct RoomColumn: Equatable {
    /// 0: less than one row would be left.
    let list: CGFloat
    /// Which of the lines around the list are shown.
    let shown: [Bool]
}

enum LayoutRules {
    /// The height that a row needs at the usual text size.
    static let row: CGFloat = 44

    /// `bottom`: what stands below the list in any case. `optional`: the heights of the lines that may come, the
    /// most important one first; each is shown only while the list keeps a `row` beside it. The list is never a
    /// strip in which no message could be read.
    static func roomColumn(total: CGFloat, bottom: CGFloat, optional: [CGFloat], row: CGFloat) -> RoomColumn {
        var left = total - bottom
        guard left >= row else { return RoomColumn(list: 0, shown: optional.map { $0 == 0 }) }
        let shown = optional.map { height in
            guard height == 0 || left - height >= row else { return false }
            left -= height
            return true
        }
        return RoomColumn(list: left, shown: shown)
    }
}
