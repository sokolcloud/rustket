import QuartzCore
import UIKit
import XCTest

/// Notes in every frame where the lines of a collection view with a diffable data source are on screen,
/// animations included: a line that jumps for one frame and comes back is seen too.
@MainActor
final class ListRecorder: NSObject {
    /// All places are the window's.
    struct Frame {
        let time: CFTimeInterval
        let offset: CGFloat
        /// The list's upper end below what its insets cover, and its lower end.
        let top: CGFloat
        let bottom: CGFloat
        let lines: [AnyHashable: CGRect]

        /// The lines of which at least a point is seen.
        var seen: Set<AnyHashable> {
            Set(lines.filter { $0.value.maxY >= top + 1 && $0.value.minY <= bottom - 1 }.keys)
        }
    }

    struct Movement: CustomStringConvertible {
        /// The largest from one frame to the next.
        var step: CGFloat = 0
        /// The largest from where the line was at first.
        var drift: CGFloat = 0
        /// The largest from one frame to the next that the scroll does not explain. Only while nothing above
        /// the lines changes: a list that keeps its place scrolls by what came or went there.
        var beside: CGFloat = 0
        /// The largest of the scroll itself from one frame to the next.
        var scroll: CGFloat = 0
        /// How often one of the lines was missing in a frame.
        var gone = 0
        var frames = 0
        /// The fewest and the most lines in one frame.
        var fewest = 0
        var most = 0

        var description: String {
            func text(_ value: CGFloat) -> String { String(format: "%.2f", value) }
            return "step \(text(step)) drift \(text(drift)) beside \(text(beside)) scroll \(text(scroll)) "
                + "gone \(gone) frames \(frames) lines \(fewest)-\(most)"
        }
    }

    /// Those in which the list was on screen.
    private(set) var frames: [Frame] = []
    private var ticks = 0
    private weak var list: UICollectionView?
    private var link: CADisplayLink?

    init(_ list: UICollectionView) {
        self.list = list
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

    func wait(_ frames: Int) async throws {
        let end = ticks + frames
        try await waitUntil("\(frames) frames") { self.ticks >= end }
    }

    @objc private func tick() {
        ticks += 1
        if let list, let frame = Self.frame(of: list) { frames.append(frame) }
    }

    /// Nil: the list is not on screen.
    static func frame(of list: UICollectionView) -> Frame? {
        // What is changed but not committed has new keys in cells that are still shown in their old places.
        CATransaction.flush()
        guard let window = list.window, !window.isHidden, let root = window.layer.presentation(),
            let shown = list.layer.presentation()
        else { return nil }
        var lines: [AnyHashable: CGRect] = [:]
        for cell in list.visibleCells where !cell.isHidden {
            guard let path = list.indexPath(for: cell), let key = list.key(at: path),
                let layer = cell.layer.presentation()
            else { continue }
            lines[key] = layer.convert(layer.bounds, to: root)
        }
        let place = shown.convert(shown.bounds, to: root)
        return Frame(
            time: CACurrentMediaTime(), offset: shown.bounds.minY, top: place.minY + list.adjustedContentInset.top,
            bottom: place.maxY, lines: lines)
    }

    /// Of these lines in the frames from `start` on, measured from where they were in `first` or, without it,
    /// in the first of these frames.
    func movement(of keys: Set<AnyHashable>, from start: Int = 0, since first: Frame? = nil) -> Movement {
        let frames = frames.dropFirst(start)
        var result = Movement()
        result.frames = frames.count
        result.fewest = frames.map(\.lines.count).min() ?? 0
        result.most = frames.map(\.lines.count).max() ?? 0
        for (one, two) in zip(frames, frames.dropFirst()) {
            result.scroll = max(result.scroll, abs(two.offset - one.offset))
        }
        for key in keys {
            var from = first?.lines[key]?.minY
            var last: (y: CGFloat, offset: CGFloat)? = first.flatMap { first in from.map { ($0, first.offset) } }
            for frame in frames {
                guard let y = frame.lines[key]?.minY else {
                    result.gone += 1
                    continue
                }
                if let last {
                    result.step = max(result.step, abs(y - last.y))
                    result.beside = max(result.beside, abs(y - last.y + frame.offset - last.offset))
                }
                last = (y, frame.offset)
                result.drift = max(result.drift, abs(y - (from ?? y)))
                from = from ?? y
            }
        }
        return result
    }
}

/// The type of a list's keys can be private to it.
@MainActor
private protocol LineSource {
    func key(_ path: IndexPath) -> AnyHashable?
}

extension UICollectionViewDiffableDataSource: LineSource {
    fileprivate func key(_ path: IndexPath) -> AnyHashable? { itemIdentifier(for: path).map(AnyHashable.init) }
}

extension UICollectionView {
    /// Nil without a diffable data source too.
    func key(at path: IndexPath) -> AnyHashable? { (dataSource as? any LineSource)?.key(path) }
}
