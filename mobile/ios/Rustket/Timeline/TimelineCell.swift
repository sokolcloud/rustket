import RustketKit
import SwiftUI
import UIKit

/// What the collection view knows of a line; UIKit may print it.
struct TimelineKey: Hashable, Sendable, Unprinted {
    let id: String
}

/// As wide as its column. By itself a cell in a layout of our own asks how high its text is in one long row.
final class TimelineCell: UICollectionViewCell {
    /// So strong is the accent behind a lit line: every colour of its words can still be read on it.
    static let strength: CGFloat = 0.16

    /// A cell that waits may hold so many. Drawing a row into an empty cell costs the scroll time, and rows with more are
    /// rare.
    static let mostPictures = 4

    private var isLit = false
    /// Its line, and how many pictures that has.
    var holds: (line: String, pictures: Int)?
    /// Draws its line anew; nil: it stands there.
    private var refill: (() -> Void)?

    var isEmptied: Bool { refill != nil }

    override init(frame: CGRect) {
        super.init(frame: frame)
        // Behind the line and as large as it: nothing of it moves.
        let ground = UIView()
        ground.backgroundColor = UIColor(resource: .accent).withAlphaComponent(Self.strength)
        ground.alpha = 0
        backgroundView = ground
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// Nothing for a line that has gone.
    func show(_ line: TimelineLine?, _ item: TimelineItem?, _ drawing: TimelineDrawing) {
        refill = nil
        guard let line, let item else {
            contentConfiguration = nil
            return
        }
        contentConfiguration = UIHostingConfiguration {
            TimelineLineView(line: line, item: item, drawing: drawing)
                .environment(\.texts, drawing.texts)
                .environment(\.avatars, drawing.avatars)
                .environment(\.pictures, drawing.pictures)
                .environment(\.emoji, drawing.emoji)
        }
        .margins(.all, 0)
        // Else a line of one row of text can be higher than its text.
        .minSize(width: 0, height: 0)
    }

    /// A line of the room's end.
    func show(_ line: some View, texts: Texts) {
        refill = nil
        contentConfiguration = UIHostingConfiguration { line.environment(\.texts, texts) }
            .margins(.all, 0)
            .minSize(width: 0, height: 0)
    }

    /// It has left the screen, and waits. `draw` gets its line if it comes back with that.
    func dropPictures(_ draw: @escaping (String) -> Void) {
        guard let holds, holds.pictures > Self.mostPictures else { return }
        contentConfiguration = nil
        refill = { draw(holds.line) }
    }

    func fill() { refill?() }

    /// The message that a link or a quote led to. `fades`: it goes slowly.
    func light(_ isLit: Bool, fades: Bool = false) {
        guard isLit != self.isLit else { return }
        self.isLit = isLit
        guard fades, !isLit else { return ground(isLit) }
        UIView.animate(withDuration: 0.4, delay: 0, options: .allowUserInteraction) {
            self.backgroundView?.alpha = isLit ? 1 : 0
        }
    }

    /// The next line of the cell has nothing to do with it, not even with its fading.
    override func prepareForReuse() {
        super.prepareForReuse()
        isLit = false
        ground(false)
    }

    /// At once, whatever moves around it.
    private func ground(_ isLit: Bool) {
        UIView.performWithoutAnimation {
            backgroundView?.alpha = isLit ? 1 : 0
            backgroundView?.layer.removeAllAnimations()
        }
    }

    override func preferredLayoutAttributesFitting(
        _ attributes: UICollectionViewLayoutAttributes
    ) -> UICollectionViewLayoutAttributes {
        // The list asks this of a cell that it takes back, before it shows it.
        fill()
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
