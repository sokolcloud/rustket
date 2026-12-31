import ImageIO
import RustketKit
import UIKit

/// Plays a picture that moves: in order, on a queue of its own, at most `ahead` frames before the one on screen. A frame
/// stays until the next one is made. Stopped it goes on where it stood; a new player begins at the first frame, since a
/// WebP can be read from its start only.
@MainActor
final class MovingPlayer {
    static let ahead = 3
    /// The longer side of a frame, in pixels: four of them are in memory.
    private static let pixels = 2048
    /// One for all players: two never decode at once.
    private static let queue = DispatchQueue(
        label: "moving pictures", qos: .userInitiated, autoreleaseFrequency: .workItem)

    /// The file as the decoder has it, used on that queue alone.
    private final class Film: @unchecked Sendable {
        private let path: String
        private let frames: Int
        private var source: CGImageSource?

        init(_ path: String, frames: Int) { (self.path, self.frames) = (path, frames) }

        /// Nil: it cannot be made.
        func frame(_ number: Int) -> UIImage? {
            guard let source = source ?? open() else { return nil }
            self.source = source
            let options =
                [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceShouldCacheImmediately: true,
                    kCGImageSourceThumbnailMaxPixelSize: MovingPlayer.pixels,
                ] as CFDictionary
            guard number < frames, let frame = CGImageSourceCreateThumbnailAtIndex(source, number, options) else {
                return nil
            }
            // As every picture of the app: one of 16 bits a colour would take twice the memory.
            return Pictures.drawn(frame, width: frame.width, height: frame.height)
        }

        private func open() -> CGImageSource? {
            guard let file = try? Data(contentsOf: URL(fileURLWithPath: path), options: .mappedIfSafe) else {
                return nil
            }
            return CGImageSourceCreateWithData(file as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
        }
    }

    /// The link keeps its target.
    @MainActor
    private final class Ticks: NSObject {
        weak var player: MovingPlayer?

        @objc func tick(_ link: CADisplayLink) {
            guard let player else { return link.invalidate() }
            player.tick(link)
        }
    }

    /// Puts a frame on screen.
    var show: (UIImage) -> Void = { _ in }
    /// It has run as often as its file says.
    var ended: () -> Void = {}

    private let film: Film
    private let pauses: [Int]
    private let runs: Int
    private var link: CADisplayLink?
    private var ready: [(image: UIImage, number: Int)] = []
    /// The next one to be made.
    private var next = 0
    private var isMaking = false
    /// Of those that could not be made, without one between them.
    private var failed = 0
    /// How often it has begun since it was at its end.
    private var begun = 0
    /// Grows with each end: a frame that was being made then is not shown at the next start.
    private var ends = 0
    /// When the frame on screen has stood long enough.
    private var due: CFTimeInterval = 0
    private(set) var framesShown = 0
    private(set) var mostReady = 0

    init(_ path: String, _ picture: MovingPicture) {
        film = Film(path, frames: picture.frames)
        (pauses, runs) = (picture.pauses, picture.runs)
    }

    deinit { link?.invalidate() }

    var isPlaying: Bool { link != nil }

    func play() {
        guard link == nil, !pauses.isEmpty else { return }
        let ticks = Ticks()
        ticks.player = self
        let link = CADisplayLink(target: ticks, selector: #selector(Ticks.tick))
        link.add(to: .main, forMode: .common)
        self.link = link
        make()
    }

    func stop() {
        link?.invalidate()
        link = nil
        due = 0
    }

    private func make() {
        guard isPlaying, !isMaking, ready.count < Self.ahead else { return }
        isMaking = true
        let number = next
        next = (next + 1) % pauses.count
        Self.queue.async { [film, ends, weak self] in
            // Nobody waits for it any more.
            guard self != nil else { return }
            let image = film.frame(number)
            Task { @MainActor [weak self] in self?.made(image, number, ends) }
        }
    }

    private func made(_ image: UIImage?, _ number: Int, _ ends: Int) {
        isMaking = false
        if ends != self.ends {
            // Of the runs before.
        } else if let image {
            failed = 0
            ready.append((image, number))
            mostReady = max(mostReady, ready.count)
        } else {
            failed += 1
            if failed >= pauses.count { return end() }
        }
        make()
    }

    private func end() {
        stop()
        ready = []
        (next, begun) = (0, 0)
        ends += 1
        ended()
    }

    private func tick(_ link: CADisplayLink) {
        guard link.timestamp >= due, !ready.isEmpty else { return make() }
        let (image, number) = ready.removeFirst()
        if number == 0 {
            if runs > 0, begun >= runs { return end() }
            begun += 1
        }
        // One that came late does not hurry those behind it.
        due = max(due, link.timestamp - 0.05) + Double(pauses[number]) / 1000
        framesShown += 1
        show(image)
        make()
    }
}
