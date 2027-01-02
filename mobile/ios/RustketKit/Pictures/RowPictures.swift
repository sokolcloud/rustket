import Foundation
import Observation

/// One place on screen for one picture. Whoever reads it is drawn anew with this picture and with no other.
/// It can be made and thrown away without having been on screen: then its end is the end of its wish.
@MainActor
@Observable
public final class PictureViewer<Picture: Sendable> {
    /// Grows with each change of what stands there.
    private var changes = 0
    /// Grows when the picture has failed, or is asked for again after that.
    private var failures = 0

    @ObservationIgnored private let id = UUID()
    @ObservationIgnored private weak var loader: PictureLoader<Picture>?
    @ObservationIgnored private var wanted: (server: String, address: String, whole: WholeFile?, pixels: Int)?
    /// What stands in the place, and what its row says of it, each as last drawn: the one can be drawn without the other.
    @ObservationIgnored private var drawn = PictureShown.loading
    @ObservationIgnored private var said = PictureShown.loading

    public init() {}

    deinit {
        guard let loader else { return }
        Task { @MainActor [id] in loader.leave(id) }
    }

    /// What stands there now; it is fetched if need be.
    public func look(
        from loader: PictureLoader<Picture>, server: String, address: String, whole: WholeFile? = nil, pixels: Int
    ) -> PictureLoader<Picture>.Look {
        _ = changes
        let look = ask(loader, server, address, whole, pixels)
        drawn = look.shown
        return look
    }

    /// The same for one that need not know when the picture comes, but when it fails.
    func shown(
        from loader: PictureLoader<Picture>, server: String, address: String, whole: WholeFile?, pixels: Int
    ) -> PictureShown {
        _ = failures
        said = ask(loader, server, address, whole, pixels).shown
        return said
    }

    private func ask(
        _ loader: PictureLoader<Picture>, _ server: String, _ address: String, _ whole: WholeFile?, _ pixels: Int
    ) -> PictureLoader<Picture>.Look {
        if self.loader !== loader { leave() }
        self.loader = loader
        wanted = (server, address, whole, pixels)
        return loader.look(server: server, address: address, whole: whole, pixels: pixels, for: id) { [weak self] in
            self?.told($0.shown)
        }
    }

    /// Neither memory is written here: what has been told is not drawn yet.
    private func told(_ shown: PictureShown) {
        changes += 1
        tellRow(shown)
    }

    private func tellRow(_ shown: PictureShown) {
        if shown != said, shown.isFailure || said.isFailure { failures += 1 }
    }

    /// Asks for a picture that failed once more, now.
    public func again() { loader?.again(id) }

    /// It is not on screen any more.
    public func leave() { loader?.leave(id) }

    /// It is on screen again, and nobody has drawn it anew: it hears of what has come or failed meanwhile. A picture
    /// that has gone from the memory stays until it is there again.
    public func comesBack() {
        guard let loader, let wanted else { return }
        let now = ask(loader, wanted.server, wanted.address, wanted.whole, wanted.pixels).shown
        if now != drawn, now != .loading || drawn.isFailure { changes += 1 }
        tellRow(now)
    }
}

extension PictureShown {
    fileprivate var isFailure: Bool { self == .failed || self == .file }
}

/// The pictures of the row that is drawn, by their numbers.
@MainActor
public final class RowPictures<Picture: Sendable> {
    private struct Source {
        let loader: PictureLoader<Picture>
        let server: String
        /// Pixels in a point.
        let scale: Double

        /// By the place alone and not by the width of the row, so that a turned phone asks for nothing anew.
        func pixels(_ picture: PictureLook) -> Int { Int((picture.place.longer * scale).rounded(.up)) }
    }

    private var source: Source?
    private var viewers: [Int: PictureViewer<Picture>] = [:]
    /// Nil: nobody has asked for one.
    private var ownEmoji: RowEmoji<Picture>?

    public init() {}

    var hasAskedForEmoji: Bool { ownEmoji != nil }

    /// The server's own emoji in its words and reactions. Made for the first that asks: most rows have none.
    public var emoji: RowEmoji<Picture> {
        if let ownEmoji { return ownEmoji }
        let emoji = RowEmoji<Picture>()
        ownEmoji = emoji
        return emoji
    }

    /// The row that is drawn has only these from now on.
    public func keep(_ emoji: Set<EmojiLook>, inLargestText: Bool) {
        ownEmoji?.keep(emoji, inLargestText: inLargestText)
    }

    /// What stands in the places of these, the only ones of the row from now on. Whoever asks is drawn anew when one
    /// of them fails or is asked for again, but not when one comes. Without a `loader` they stay empty.
    public func shown(
        _ pictures: [PictureLook], from loader: PictureLoader<Picture>?, server: String, scale: Double
    ) -> [PictureShown] {
        source = loader.map { Source(loader: $0, server: server, scale: scale) }
        let numbers = Set(pictures.map(\.number))
        for number in viewers.keys where source == nil || !numbers.contains(number) {
            viewers.removeValue(forKey: number)?.leave()
        }
        guard let source else { return pictures.map { _ in .loading } }
        return pictures.map { picture in
            let viewer = viewers[picture.number] ?? PictureViewer()
            viewers[picture.number] = viewer
            return viewer.shown(
                from: source.loader, server: source.server, address: picture.address, whole: picture.whole,
                pixels: source.pixels(picture))
        }
    }

    /// One of those. Whoever asks is drawn anew with it alone.
    public func look(_ picture: PictureLook) -> PictureLoader<Picture>.Look {
        guard let source, let viewer = viewers[picture.number] else { return .loading }
        return viewer.look(
            from: source.loader, server: source.server, address: picture.address, whole: picture.whole,
            pixels: source.pixels(picture))
    }

    /// Asks once more for one that failed.
    public func again(_ picture: PictureLook) { viewers[picture.number]?.again() }

    /// For all that failed.
    public func again() { for viewer in viewers.values { viewer.again() } }

    public func comesBack() {
        for viewer in viewers.values { viewer.comesBack() }
        ownEmoji?.comesBack()
    }

    /// The row has left the screen.
    public func leave() {
        for viewer in viewers.values { viewer.leave() }
        ownEmoji?.leave()
    }
}

extension PictureViewer: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension RowPictures: CustomReflectable {
    /// `dump` would print the addresses.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
