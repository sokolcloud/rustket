import RustketKit
import UIKit

/// One column of lines over a table of their heights. A line is measured when its cell comes on screen; what was
/// on screen before stays where it is then.
final class TimelineLayout: UICollectionViewLayout {
    /// Rather too high than too low: as many lines come on screen at once as would fit by it, and each of them can
    /// be a long one.
    private static let estimate: CGFloat = 120

    var table = HeightTable(estimate: TimelineLayout.estimate)
    /// A finger, a fling or the app moves the list: then its end is not held.
    var isMoving: () -> Bool = { false }
    /// Empty above lines that do not fill the list.
    private var lead: CGFloat = 0

    override func prepare() {
        super.prepare()
        guard let list = collectionView else { return }
        table.fit(
            HeightTable.Space(
                width: Int((column.width * scale).rounded()),
                textSize: list.traitCollection.preferredContentSizeCategory.rawValue
                    + (list.traitCollection.legibilityWeight == .bold ? " bold" : "")))
        lead = currentLead
    }

    /// Beside the camera of a turned phone nothing is drawn.
    private var column: (x: CGFloat, width: CGFloat) {
        guard let list = collectionView else { return (0, 0) }
        let insets = list.safeAreaInsets
        return (insets.left, max(0, list.bounds.width - insets.left - insets.right))
    }

    private var scale: CGFloat { max(1, collectionView?.traitCollection.displayScale ?? 1) }

    private var currentLead: CGFloat {
        guard let list = collectionView else { return 0 }
        let insets = list.adjustedContentInset
        return TimelineAnchor.lead(
            table.end, list: list.bounds.height, topInset: insets.top, bottomInset: insets.bottom)
    }

    override var collectionViewContentSize: CGSize {
        CGSize(width: collectionView?.bounds.width ?? 0, height: lead + table.end)
    }

    /// Of the line in the content.
    func frame(_ index: Int) -> CGRect {
        let column = column
        return CGRect(x: column.x, y: lead + table.top(index), width: column.width, height: table.height(index))
    }

    /// The lines of which something lies between the two places of the content.
    func lines(from upper: CGFloat, to lower: CGFloat) -> Range<Int> {
        table.lines(from: upper - lead, to: lower - lead)
    }

    /// How these lines stand, seen from the upper place; at least one message is among them, the next one or the last.
    func standing(from upper: CGFloat, to lower: CGFloat) -> [TimelineStanding.Line] {
        var shown = lines(from: upper, to: lower)
        let all = table.lines
        if !shown.isEmpty, !all[shown].contains(where: \.isMessage) {
            if let next = all[shown.upperBound...].firstIndex(where: \.isMessage) {
                shown = shown.lowerBound..<next + 1
            } else if let last = all[..<shown.lowerBound].lastIndex(where: \.isMessage) {
                shown = last..<shown.upperBound
            }
        }
        return shown.map { index in
            let frame = frame(index)
            return TimelineStanding.Line(all[index], top: frame.minY - upper, bottom: frame.maxY - upper)
        }
    }

    override func layoutAttributesForElements(in rect: CGRect) -> [UICollectionViewLayoutAttributes]? {
        lines(from: rect.minY, to: rect.maxY).compactMap {
            layoutAttributesForItem(at: IndexPath(item: $0, section: 0))
        }
    }

    override func layoutAttributesForItem(at path: IndexPath) -> UICollectionViewLayoutAttributes? {
        guard table.lines.indices.contains(path.item) else { return nil }
        let attributes = UICollectionViewLayoutAttributes(forCellWith: path)
        attributes.frame = frame(path.item)
        return attributes
    }

    override func shouldInvalidateLayout(forBoundsChange bounds: CGRect) -> Bool {
        bounds.size != collectionView?.bounds.size
    }

    // The heights

    /// Lets the lines come on screen one by one while the list opens: until one is measured it fills the screen.
    func opens(_ isOpening: Bool) {
        guard let list = collectionView else { return }
        var new = HeightTable(estimate: isOpening ? max(Self.estimate, list.bounds.height) : Self.estimate)
        if let space = table.space { new.fit(space) }
        new.show(table.lines)
        for index in table.lines.indices where table.isMeasured(index) { new.measured(index, table.height(index)) }
        table = new
        invalidateLayout()
    }

    private func pixels(_ height: CGFloat) -> CGFloat { (height * scale).rounded(.up) / scale }

    /// The line is as high as it was thought to be.
    func confirms(_ index: Int, _ height: CGFloat) -> Bool {
        guard pixels(height) == table.height(index) else { return false }
        table.measured(index, table.height(index))
        return true
    }

    override func shouldInvalidateLayout(
        forPreferredLayoutAttributes preferred: UICollectionViewLayoutAttributes,
        withOriginalAttributes original: UICollectionViewLayoutAttributes
    ) -> Bool {
        let index = original.indexPath.item
        guard table.lines.indices.contains(index) else { return false }
        let height = pixels(preferred.size.height)
        if height != table.height(index) { return true }
        table.measured(index, height)
        return false
    }

    override func invalidationContext(
        forPreferredLayoutAttributes preferred: UICollectionViewLayoutAttributes,
        withOriginalAttributes original: UICollectionViewLayoutAttributes
    ) -> UICollectionViewLayoutInvalidationContext {
        let context = super.invalidationContext(
            forPreferredLayoutAttributes: preferred, withOriginalAttributes: original)
        let index = original.indexPath.item
        guard let list = collectionView, table.lines.indices.contains(index) else { return context }
        let still = still(in: list)
        let (place, height) = (lead + table.top(still), lead + table.end)
        table.measured(index, pixels(preferred.size.height))
        lead = currentLead
        context.contentSizeAdjustment.height = lead + table.end - height
        // Lines that do not fill the list stand at its end by themselves.
        if lead == 0 {
            context.contentOffsetAdjustment.y = table.top(still) - place
        }
        return context
    }

    /// The line whose top stays when another one gets its height; the number of lines stands for the end. Only a
    /// line with a height of its own was on screen before: one that came with the same movement may be anywhere.
    private func still(in list: UICollectionView) -> Int {
        let room = ScrollRoom(
            content: lead + table.end, list: list.bounds.height, topInset: list.adjustedContentInset.top,
            bottomInset: list.adjustedContentInset.bottom)
        let offset = list.contentOffset.y
        if !isMoving(), TimelineAnchor.isAtBottom(offset, in: room) { return table.lines.count }
        let shown = lines(from: offset, to: offset + list.bounds.height)
        let known = shown.filter(table.isMeasured)
        let top = offset + room.topInset
        return known.first { lead + table.top($0) >= top } ?? known.last ?? shown.lowerBound
    }
}
