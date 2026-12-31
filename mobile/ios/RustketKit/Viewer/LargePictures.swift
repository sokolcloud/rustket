import Foundation
import Observation
import RustketCore

/// The pictures of a viewer in memory: the shown one and at most one neighbour, and the small one of the row until the
/// large one is there. The page of the viewer keeps it.
@MainActor
@Observable
public final class LargePictures<Picture: Sendable> {
    /// Makes a picture of the file at this path, with no side longer than so many pixels, off the main actor; nil: it
    /// is none.
    public typealias Decode = @Sendable (_ path: String, _ pixels: Int) async -> Picture?

    private var held: [FilePlace: (file: LocalFile, picture: Picture)] = [:]
    /// Of the shown picture: the loader empties its memory in the background.
    private var small: (place: FilePlace, picture: Picture)?

    @ObservationIgnored private weak var viewer: ViewerModel?
    @ObservationIgnored private let disk: any FileDisk
    @ObservationIgnored private let rows: PictureLoader<Picture>?
    @ObservationIgnored private let server: String
    @ObservationIgnored private let decode: Decode
    @ObservationIgnored private var wishes: [LargeWish] = []
    /// One at a time: the memory of two in the making would add up.
    @ObservationIgnored private var making: LargeWish?

    /// `rows`: the loader of the pictures in the rows, `server`: its name for this workspace.
    public init(of viewer: ViewerModel, rows: PictureLoader<Picture>?, server: String, decode: @escaping Decode) {
        self.viewer = viewer
        self.rows = rows
        self.server = server
        self.decode = decode
        disk = viewer.disk
        viewer.hold(by: self)
    }

    /// Of the shown picture or its neighbour. Nil: it is not there.
    public func large(_ picture: ViewerPicture) -> Picture? { held[picture.place]?.picture }

    /// The one that a row has drawn, whatever its size. Nil: no row has one.
    public func small(_ picture: ViewerPicture) -> Picture? {
        if let small, small.place == picture.place { return small.picture }
        return kept(picture)
    }

    private func kept(_ picture: ViewerPicture) -> Picture? {
        picture.look.flatMap { rows?.kept(server: server, address: $0.address) }
    }

    private func next() {
        guard making == nil, let wish = wishes.first(where: { held[$0.place]?.file != $0.file }) else { return }
        making = wish
        Task { [weak self, disk, decode] in
            let made = await Self.made(wish.file, disk, decode)
            self?.ended(wish, made)
        }
    }

    private nonisolated static func made(
        _ file: LocalFile, _ disk: any FileDisk, _ decode: Decode
    ) async -> (end: LargeEnd, picture: Picture?) {
        guard let start = await disk.start(of: file.path, MovingPicture.most) else { return (.fileIsGone, nil) }
        guard PictureRules.mayDecode(type: file.type, start) else { return (.notAPicture, nil) }
        let moves = MovingPicture.moves(start, size: file.bytes)
        guard let picture = await decode(file.path, ViewerModel.pixels) else {
            // It can have gone meanwhile.
            return (disk.isThere(file.path) ? .notAPicture : .fileIsGone, nil)
        }
        return (.picture(moves: moves), picture)
    }

    private func ended(_ wish: LargeWish, _ made: (end: LargeEnd, picture: Picture?)) {
        making = nil
        if wishes.contains(wish) {
            if let picture = made.picture {
                held[wish.place] = (wish.file, picture)
            } else {
                // The viewer wishes again if it may.
                wishes.removeAll { $0 == wish }
            }
            viewer?.made(wish, made.end)
        }
        next()
    }
}

extension LargePictures: LargeHolder {
    func hold(_ wishes: [LargeWish], shown: ViewerPicture) {
        if small?.place != shown.place, small != nil || kept(shown) != nil {
            small = kept(shown).map { (shown.place, $0) }
        }
        self.wishes = wishes
        for (place, one) in held where !wishes.contains(LargeWish(place: place, file: one.file)) { held[place] = nil }
        next()
    }

    func close() {
        wishes = []
        held = [:]
        small = nil
    }
}

extension LargePictures: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
