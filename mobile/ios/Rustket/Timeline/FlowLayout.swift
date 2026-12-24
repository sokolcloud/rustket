import SwiftUI

/// Views beside each other on the baseline of their first texts, in as many rows as they need. Each is measured
/// once, at the whole width: one that is too wide for a row wraps its own text.
struct FlowLayout: Layout {
    var spacing: CGFloat = 8
    var rowSpacing: CGFloat = 4

    struct Rows {
        fileprivate var width: CGFloat?
        fileprivate var places: [CGPoint] = []
        fileprivate var size = CGSize.zero
    }

    func makeCache(subviews: Subviews) -> Rows { Rows() }

    func updateCache(_ rows: inout Rows, subviews: Subviews) { rows = Rows() }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache rows: inout Rows) -> CGSize {
        arrange(subviews, width: max(0, proposal.width ?? .infinity), &rows)
        return rows.size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache rows: inout Rows) {
        arrange(subviews, width: bounds.width, &rows)
        for (view, place) in zip(subviews, rows.places) {
            view.place(
                at: CGPoint(x: bounds.minX + place.x, y: bounds.minY + place.y), proposal: Self.proposal(bounds.width))
        }
    }

    private static func proposal(_ width: CGFloat) -> ProposedViewSize {
        ProposedViewSize(width: width.isFinite ? width : nil, height: nil)
    }

    private func arrange(_ views: Subviews, width: CGFloat, _ rows: inout Rows) {
        guard rows.width != width else { return }
        rows = Rows(width: width)
        var (x, y) = (CGFloat(0), CGFloat(0))
        // Of the row that is being filled: how far its views reach above and below their baseline.
        var row: [(index: Int, x: CGFloat, above: CGFloat)] = []
        var (above, below) = (CGFloat(0), CGFloat(0))
        rows.places = Array(repeating: .zero, count: views.count)
        func end(_ rows: inout Rows) {
            for view in row { rows.places[view.index] = CGPoint(x: view.x, y: y + above - view.above) }
            y += above + below
            (row, above, below) = ([], 0, 0)
        }
        for (index, view) in views.enumerated() {
            let size = view.dimensions(in: Self.proposal(width))
            // Half a point: the place is rounded to pixels.
            if !row.isEmpty, x + spacing + size.width > width + 0.5 {
                end(&rows)
                y += rowSpacing
                x = 0
            } else if !row.isEmpty {
                x += spacing
            }
            let baseline = size[.firstTextBaseline]
            row.append((index, x, baseline))
            above = max(above, baseline)
            below = max(below, size.height - baseline)
            x += size.width
            rows.size.width = max(rows.size.width, x)
        }
        end(&rows)
        rows.size.height = y
    }
}
