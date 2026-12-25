import SwiftUI
import UIKit

/// A SwiftUI view between those of UIKit. Its size is asked for and right at once: nothing around it is laid out for a
/// size that comes later.
final class HostedView: UIView {
    private var content: (any UIView & UIContentView)?
    /// The same words in no window. What stands under a bar would add the bar to its height, whether told to ignore the
    /// safe area or not, and on a phone that turns the composer does so for a moment.
    private var ruler: (any UIView & UIContentView)?
    private var known: (width: CGFloat?, traits: UITraitCollection, size: CGSize)?

    func show(_ view: some View) {
        // Else a line of one row of text can be higher than its text.
        let new = UIHostingConfiguration { view }.margins(.all, 0).minSize(width: 0, height: 0)
        known = nil
        UIView.performWithoutAnimation {
            if let content {
                content.configuration = new
                ruler?.configuration = new
            } else {
                let made = new.makeContentView()
                made.backgroundColor = .clear
                addSubview(made)
                content = made
                ruler = new.makeContentView()
            }
            setNeedsLayout()
        }
    }

    /// Nil: as wide as it likes to be.
    func size(width: CGFloat? = nil) -> CGSize {
        if let known, known.width == width, known.traits == traitCollection { return known.size }
        guard let ruler else { return .zero }
        // All that a height hangs on: the typing line is another one on a turned phone.
        ruler.traitOverrides.preferredContentSizeCategory = traitCollection.preferredContentSizeCategory
        ruler.traitOverrides.legibilityWeight = traitCollection.legibilityWeight
        ruler.traitOverrides.verticalSizeClass = traitCollection.verticalSizeClass
        ruler.traitOverrides.horizontalSizeClass = traitCollection.horizontalSizeClass
        ruler.updateTraitsIfNeeded()
        let size = ruler.systemLayoutSizeFitting(
            CGSize(width: width ?? 0, height: 0),
            withHorizontalFittingPriority: width == nil ? .fittingSizeLevel : .required,
            verticalFittingPriority: .fittingSizeLevel)
        known = (width, traitCollection, size)
        return size
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        content?.frame = bounds
    }
}

extension HostedView: CustomReflectable {
    /// `dump` would print its words.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// A line of words that scrolls where not all of it has room.
final class HostedLine: UIScrollView {
    private let words = HostedView()

    init() {
        super.init(frame: .zero)
        contentInsetAdjustmentBehavior = .never
        // A tap on the clock is the list's.
        scrollsToTop = false
        alwaysBounceVertical = false
        addSubview(words)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    func show(_ view: some View) {
        words.show(view)
        contentOffset = .zero
        setNeedsLayout()
    }

    func height(width: CGFloat) -> CGFloat { words.size(width: width).height.rounded(.up) }

    override func layoutSubviews() {
        super.layoutSubviews()
        let size = CGSize(width: bounds.width, height: height(width: bounds.width))
        words.frame = CGRect(origin: .zero, size: size)
        if contentSize != size { contentSize = size }
        isScrollEnabled = size.height > bounds.height
    }
}
