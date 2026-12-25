#if DEBUG
    import QuartzCore
    import RustketKit
    import UIKit

    /// Notes in every frame where the lines of a timeline are on screen, animations included.
    @MainActor
    final class TimelineRecorder: NSObject {
        /// All places are the window's.
        struct Frame {
            let time: CFTimeInterval
            let offset: CGFloat
            let movement: TimelineController.Movement
            /// Where the finger is that moves the list.
            let finger: CGFloat?
            /// What is not covered.
            let free: ClosedRange<CGFloat>
            let lines: [String: ClosedRange<CGFloat>]
        }

        private(set) var frames: [Frame] = []
        private(set) var ticks = 0
        /// Before the frame is noted.
        var beforeFrame: (() -> Void)?
        /// Gets every frame, and then none is kept here. Nil: the list is not on screen.
        var tells: ((Frame?, CFTimeInterval) -> Void)?
        private weak var controller: TimelineController?
        private var link: CADisplayLink?

        init(_ controller: TimelineController) {
            self.controller = controller
        }

        /// It is kept until `stop`.
        func start() {
            let link = CADisplayLink(target: self, selector: #selector(tick))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        func stop() {
            link?.invalidate()
            link = nil
        }

        func clear() { frames = [] }

        @objc private func tick(_ link: CADisplayLink) {
            ticks += 1
            beforeFrame?()
            let frame = controller.flatMap { Self.frame(of: $0, at: link.targetTimestamp) }
            if let tells { return tells(frame, link.targetTimestamp) }
            if let frame { frames.append(frame) }
        }

        /// Nil: the list is not on screen.
        static func frame(of controller: TimelineController, at time: CFTimeInterval = 0) -> Frame? {
            // Else what is changed but not committed is seen in its old place.
            CATransaction.flush()
            guard let list = controller.viewIfLoaded as? UICollectionView, let window = list.window, !window.isHidden,
                let root = window.layer.presentation(), let shown = list.layer.presentation()
            else { return nil }
            let place = shown.convert(shown.bounds, to: root)
            let insets = list.adjustedContentInset
            let free = (place.minY + insets.top)...max(place.minY + insets.top, place.maxY - insets.bottom)
            var lines: [String: ClosedRange<CGFloat>] = [:]
            for cell in list.visibleCells where !cell.isHidden && !list.isHidden {
                guard let path = list.indexPath(for: cell), let line = controller.line(path.item),
                    let layer = cell.layer.presentation()
                else { continue }
                let frame = layer.convert(layer.bounds, to: root)
                guard frame.maxY > place.minY, frame.minY < place.maxY else { continue }
                lines[line.id] = frame.minY...frame.maxY
            }
            let finger = list.isTracking ? list.panGestureRecognizer.location(in: nil).y : nil
            return Frame(
                time: time, offset: shown.bounds.minY, movement: controller.movement, finger: finger, free: free,
                lines: lines)
        }
    }
#endif
