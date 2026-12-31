import Foundation
import Observation
import RustketCore

/// The pictures of a viewer in memory: the shown one and at most one neighbour, and the small one of the row until the
/// large one is there. The page of the viewer keeps it: made as the first value of a `@State` or when the page appears.
/// SwiftUI makes such a value again with each drawing and throws it away, which takes nothing from the one it keeps.
@MainActor
@Observable
public final class LargePictures<Picture: Sendable> {
    /// Makes a picture of the file at this path, with no side longer than so many pixels, off the main actor; nil: it
    /// is none. It runs in the one queue of the app in which the rows' pictures are made (`Pictures.queue`): "one at a
    /// time" holds here for one viewer only. It goes through `PictureFile`, as those do. Its task is cancelled when nobody
    /// wants the picture any more: it asks before it begins, and what it gives then is thrown away.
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
    @ObservationIgnored private var job: Task<Void, Never>?

    /// `rows`: the loader of the pictures in the rows, `server`: its name for this workspace.
    public init(of viewer: ViewerModel, rows: PictureLoader<Picture>?, server: String, decode: @escaping Decode) {
        self.viewer = viewer
        self.rows = rows
        self.server = server
        self.decode = decode
        disk = viewer.disk
        viewer.hold(by: self)
    }

    deinit {
        job?.cancel()
        // Another one may take its place.
        Task { @MainActor [weak viewer] in viewer?.holderHasGone() }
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
        let known = viewer?.end(of: wish)
        job = Task { [weak self, disk, decode] in
            var end =
                if let known, disk.isThere(wish.file.path) { known } else { await LargeLook.of(wish.file, on: disk) }
            var picture: Picture?
            if case .picture = end, self?.wishes.contains(wish) == true, !Task.isCancelled {
                picture = await decode(wish.file.path, ViewerModel.pixels)
                // It can have gone meanwhile.
                if picture == nil { end = disk.isThere(wish.file.path) ? .notAPicture : .fileIsGone }
            }
            self?.ended(wish, Task.isCancelled ? nil : end, picture)
        }
    }

    /// `end`: nil when it was given up.
    private func ended(_ wish: LargeWish, _ end: LargeEnd?, _ picture: Picture?) {
        making = nil
        job = nil
        if let end, wishes.contains(wish) {
            if let picture {
                held[wish.place] = (wish.file, picture)
            } else {
                // The viewer wishes again if it may.
                wishes.removeAll { $0 == wish }
            }
            viewer?.made(wish, end)
        }
        next()
    }

    private func giveUp() { if let making, !wishes.contains(making) { job?.cancel() } }
}

/// What a file's bytes say of it, before a decoder sees them.
private enum LargeLook {
    /// An SVG shows itself within so many.
    private static let start = 2 << 20

    static func of(_ file: LocalFile, on disk: any FileDisk) async -> LargeEnd {
        guard let whole = await disk.whole(file.path) else { return .fileIsGone }
        guard PictureRules.mayDecode(type: file.type, whole.prefix(start)) else { return .notAPicture }
        return .picture(MovingPicture(whole).flatMap { $0.plays ? $0 : nil })
    }
}

extension LargePictures: LargeHolder {
    func hold(_ wishes: [LargeWish], shown: ViewerPicture) {
        if small?.place != shown.place, small != nil || kept(shown) != nil {
            small = kept(shown).map { (shown.place, $0) }
        }
        self.wishes = wishes
        giveUp()
        for (place, one) in held where !wishes.contains(LargeWish(place: place, file: one.file)) { held[place] = nil }
        next()
    }

    func close() {
        wishes = []
        giveUp()
        held = [:]
        small = nil
    }
}

extension LargePictures: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
