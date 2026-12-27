#if DEBUG
    import QuartzCore
    import RustketKit
    import UIKit

    /// Notes in every frame where the composer is on screen beside the lines of the list, animations included.
    @MainActor
    final class WritingRecorder: NSObject {
        /// All places are the window's.
        struct Frame {
            /// Of no lines while there is no list.
            let list: TimelineRecorder.Frame
            let hasList: Bool
            /// From its upper to its lower end.
            let composer: ClosedRange<CGFloat>
            /// Where the lines begin to be seen: below the bars and what lies over the list.
            let top: CGFloat
            /// The first line of all, when it is on screen: nothing belongs above it.
            let first: ClosedRange<CGFloat>?
            /// The composer or the list is not where it was put.
            let isUnderWay: Bool
            /// When it was looked at. The time of the frame itself is older on a busy machine.
            let seen = CACurrentMediaTime()

            /// The highest place between the bars and the composer where no line is and one belongs.
            var hole: CGFloat {
                guard hasList else { return 0 }
                var (at, worst) = (max(top, first?.lowerBound ?? top), CGFloat(0))
                for line in list.lines.values.sorted(by: { $0.lowerBound < $1.lowerBound }) {
                    worst = max(worst, min(line.lowerBound, composer.lowerBound) - at)
                    at = max(at, line.upperBound)
                }
                return max(worst, composer.lowerBound - at)
            }
        }

        private(set) var frames: [Frame] = []
        /// What was there when the frames were cleared: on a busy machine the first of them comes late.
        private(set) var before: Frame?
        private(set) var ticks = 0
        /// Before the frame is noted.
        var beforeFrame: (() -> Void)?
        /// Gets every frame, and then none is kept here. Nil: the page is not on screen.
        var tells: ((Frame?, CFTimeInterval) -> Void)?
        private weak var controller: WritingController?
        private var link: CADisplayLink?

        init(_ controller: WritingController) {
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

        func clear() {
            frames = []
            before = controller.flatMap { Self.frame(of: $0) }
        }

        /// Forgets the first ones.
        func drop(_ count: Int) { frames.removeFirst(min(count, frames.count)) }

        @objc private func tick(_ link: CADisplayLink) {
            ticks += 1
            beforeFrame?()
            let frame = controller.flatMap { Self.frame(of: $0, at: link.targetTimestamp) }
            if let tells { return tells(frame, link.targetTimestamp) }
            if let frame { frames.append(frame) }
        }

        /// Nil: the page is not on screen.
        static func frame(of controller: WritingController, at time: CFTimeInterval = 0) -> Frame? {
            // Else what is changed but not committed is seen in its old place.
            CATransaction.flush()
            let shown = controller.timeline.map { TimelineRecorder.frame(of: $0, at: time) }
            let none = TimelineRecorder.Frame(
                time: time, offset: 0, movement: .none, finger: nil, free: 0...0, lines: [:])
            guard let list = shown ?? none, let root = controller.view.window?.layer.presentation(),
                let layer = controller.composer.layer.presentation()
            else { return nil }
            let place = layer.convert(layer.bounds, to: root)
            return Frame(
                list: list, hasList: controller.timeline != nil, composer: place.minY...place.maxY,
                top: controller.view.convert(CGPoint(x: 0, y: controller.upperEnd), to: nil).y,
                first: controller.timeline?.line(0).flatMap { list.lines[$0.id] }, isUnderWay: controller.isUnderWay)
        }
    }
#endif
