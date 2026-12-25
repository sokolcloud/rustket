import UIKit

/// As wide as its column. By itself a cell in a layout of our own asks how high its text is in one long row.
final class TimelineCell: UICollectionViewCell {
    override func preferredLayoutAttributesFitting(
        _ attributes: UICollectionViewLayoutAttributes
    ) -> UICollectionViewLayoutAttributes {
        let size = contentView.systemLayoutSizeFitting(
            CGSize(width: attributes.size.width, height: 0), withHorizontalFittingPriority: .required,
            verticalFittingPriority: .fittingSizeLevel)
        attributes.size.height = size.height
        return attributes
    }
}

extension UIScrollView {
    /// What these insets leave free, from the upper edge.
    func free(_ insets: UIEdgeInsets) -> ClosedRange<CGFloat> {
        insets.top...max(insets.top, bounds.height - insets.bottom)
    }
}
