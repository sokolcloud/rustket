import RustketKit
import UIKit

/// One picture of the viewer, whole or zoomed. Two fingers, and one over a zoomed picture, are the system's own; the
/// numbers of everything else are `ZoomRules`.
final class PicturePane: UIScrollView, UIScrollViewDelegate {
    private(set) var picture: ViewerPicture
    /// A finger or its fling has changed the zoom.
    var moved: () -> Void = {}

    private let image = UIImageView()
    /// Where no picture is there yet.
    private let sign = UIImageView(image: UIImage(systemName: "photo"))
    private var rules = ZoomRules(picture: .zero, box: .zero)
    private var box = CGSize.zero
    private(set) var zoom = ViewerZoom.whole
    /// The app moves the picture, not a finger.
    private var isPutting = false

    init(_ picture: ViewerPicture) {
        self.picture = picture
        super.init(frame: .zero)
        delegate = self
        minimumZoomScale = 1
        maximumZoomScale = ViewerZoom.most
        contentInsetAdjustmentBehavior = .never
        showsHorizontalScrollIndicator = false
        showsVerticalScrollIndicator = false
        decelerationRate = .fast
        scrollsToTop = false
        // One finger over a whole picture is the page's.
        panGestureRecognizer.minimumNumberOfTouches = 2
        image.accessibilityIgnoresInvertColors = true
        addSubview(image)
        sign.tintColor = .white
        sign.alpha = 0.5
        sign.contentMode = .scaleAspectFit
        sign.bounds.size = CGSize(width: 44, height: 44)
        addSubview(sign)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    var isEmpty: Bool { image.image == nil }
    var shown: UIImage? { image.image }

    func show(_ new: UIImage?, of picture: ViewerPicture) {
        self.picture = picture
        guard new !== image.image else { return }
        image.image = new
        sign.isHidden = new != nil
        guard let new else { return }
        let fits = ZoomRules(picture: new.size, box: bounds.size)
        // The small one is the large one but for a part of a pixel: nothing moves then.
        guard abs(fits.fitted.width - rules.fitted.width) > 1 || abs(fits.fitted.height - rules.fitted.height) > 1
        else { return }
        fit(fits)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if bounds.size != box {
            box = bounds.size
            fit(ZoomRules(picture: image.image?.size ?? .zero, box: box))
        }
        // In the middle of what is seen, wherever the content is scrolled to.
        sign.center = CGPoint(x: bounds.midX, y: bounds.midY)
    }

    private func fit(_ new: ZoomRules) {
        let kept = new.kept(zoom, from: rules)
        rules = new
        isPutting = true
        zoomScale = 1
        image.frame = CGRect(origin: .zero, size: new.fitted)
        contentSize = new.fitted
        isPutting = false
        put(kept)
    }

    private func put(_ new: ViewerZoom) {
        isPutting = true
        zoomScale = new.scale
        center()
        contentOffset = CGPoint(
            x: (contentSize.width - bounds.width) / 2 - new.x, y: (contentSize.height - bounds.height) / 2 - new.y)
        isPutting = false
        zoom = new
        takeFingers()
    }

    /// A side that is shorter than the viewer stands in its middle.
    private func center() {
        let (x, y) = (
            max(0, (bounds.width - contentSize.width) / 2), max(0, (bounds.height - contentSize.height) / 2)
        )
        contentInset = UIEdgeInsets(top: y, left: x, bottom: y, right: x)
    }

    private func takeFingers() { panGestureRecognizer.minimumNumberOfTouches = zoom.isZoomed ? 1 : 2 }

    /// `isAnimated`: not where the person wants less movement.
    private func go(to new: ViewerZoom, isAnimated: Bool) {
        guard isAnimated, !UIAccessibility.isReduceMotionEnabled else { return put(new) }
        UIView.animate(
            withDuration: 0.3, delay: 0, options: [.curveEaseInOut, .allowUserInteraction, .beginFromCurrentState]
        ) { self.put(new) }
    }

    /// `place`: of the page.
    func doubleTapped(at place: CGPoint) {
        if !isEmpty { go(to: rules.doubleTapped(zoom, at: place), isAnimated: true) }
    }

    func can(_ step: ViewerStep) -> Bool { !isEmpty && rules.stepped(zoom, step) != nil }

    func step(_ step: ViewerStep) {
        if !isEmpty, let next = rules.stepped(zoom, step) { go(to: next, isAnimated: true) }
    }

    // The fingers

    private func read() {
        guard !isPutting, bounds.size == box else { return }
        zoom = ViewerZoom(
            scale: zoomScale, x: (contentSize.width - bounds.width) / 2 - contentOffset.x,
            y: (contentSize.height - bounds.height) / 2 - contentOffset.y)
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { isEmpty ? nil : image }

    func scrollViewDidZoom(_ scrollView: UIScrollView) {
        if !isPutting { center() }
        read()
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) { read() }

    func scrollViewWillBeginZooming(_ scrollView: UIScrollView, with view: UIView?) { moved() }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { moved() }

    func scrollViewDidEndZooming(_ scrollView: UIScrollView, with view: UIView?, atScale scale: CGFloat) {
        takeFingers()
        moved()
    }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
        if !decelerate { moved() }
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { moved() }
}

extension PicturePane: CustomReflectable {
    /// `dump` would print the file's name.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The shown picture for VoiceOver: one element with a value that it changes, the zoom.
final class PictureEar: UIView {
    var step: (ViewerStep) -> Void = { _ in }
    /// The double tap. False: it does nothing.
    var activated: () -> Bool = { false }

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        isAccessibilityElement = true
        accessibilityTraits = [.image, .adjustable]
        accessibilityIdentifier = "viewer.picture"
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func accessibilityIncrement() { step(.larger) }
    override func accessibilityDecrement() { step(.smaller) }
    /// Else VoiceOver would tap in the middle of the page.
    override func accessibilityActivate() -> Bool {
        _ = activated()
        return true
    }
}
