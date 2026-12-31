import Foundation
import Observation
import RustketCore

/// A file that was opened and is to be shown over the room now.
public struct HandedFile: Equatable, Sendable, Unprinted {
    public enum How: Equatable, Sendable, Unprinted {
        /// The system's page for files, with a copy whose name ends as its type wants it.
        case system(URL)
        /// The system's sheet, with a copy.
        case share(URL)
        case video(LocalFile)
        /// A sound that its message does not call one: the row has no player.
        case player(LocalFile)
    }

    /// Another one each time.
    public let number: Int
    public let place: FilePlace
    public let how: How

    fileprivate var copy: URL? {
        switch how {
        case .system(let copy), .share(let copy): copy
        case .video, .player: nil
        }
    }
}

/// What a tap on a file of a room does, and what of the files lies over the room.
@MainActor
@Observable
public final class RoomFiles {
    private enum Wish { case open, share }

    /// What is done with a file once it is there.
    private struct Waiting {
        let place: FilePlace
        let wish: Wish
        /// Of the viewer that it was asked for in.
        let viewer: Int?
    }

    /// `close(_:)` when its page has gone.
    public private(set) var handed: HandedFile? {
        didSet {
            if let copy = oldValue?.copy, copy != handed?.copy { account.copies.remove(copy) }
            if oldValue != handed { room?.coverChanged() }
        }
    }

    @ObservationIgnored weak var room: RoomModel?
    @ObservationIgnored let account: AccountFiles
    @ObservationIgnored private let isOwner: Bool
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var waiting: Waiting?
    /// Grows with each thing that the person does: what was to be opened before that is not opened any more.
    @ObservationIgnored private var asks = 0
    @ObservationIgnored private var numbers = 0
    @ObservationIgnored private let id = UUID()

    /// `own`: for a room without an account's model; they end with it.
    init(_ account: AccountFiles?, or own: () -> AccountFiles, log: @escaping @Sendable (String) -> Void) {
        self.account = account ?? own()
        isOwner = account == nil
        self.log = log
    }

    /// Whoever reads it is drawn anew with this download and with no other.
    public func state(of file: MessageFile) -> DownloadState { account.downloads.state(of: file) }

    /// Where a file of the drawn rows stands. By a person's tap on its line. What becomes of it is said back: the player
    /// has a sound itself. A picture has `PictureTap` and `RoomModel.openPicture`.
    @discardableResult
    public func tap(_ place: FilePlace) -> FileTap {
        guard let room, !room.saysGone(place), let file = room.file(at: place) else { return .none }
        room.acts()
        let downloads = account.downloads
        let state = downloads.state(of: file)
        let tap = FileTap.on(file.kind, hasAddress: file.hasAddress, state, isThere: downloads.isThere(file))
        switch tap {
        case .none, .audio: break
        case .cancel: downloads.cancel(file)
        case .download: load(file, Waiting(place: place, wish: .open, viewer: room.viewer?.number))
        case .openFile, .openVideo: if case .there(let local) = state { open(local, file, place) }
        }
        return tap
    }

    /// "Share", of a row or in the viewer: loads the file first, whatever its size.
    public func share(_ place: FilePlace) {
        guard let room, !room.saysGone(place), let file = room.file(at: place), file.hasAddress else { return }
        room.acts()
        let downloads = account.downloads
        if downloads.isThere(file), case .there(let local) = downloads.state(of: file) {
            hand(local, file, place, .share)
        } else {
            load(file, Waiting(place: place, wish: .share, viewer: room.viewer?.number))
        }
    }

    /// The page or the sheet of this one has gone. Nil: whichever is there.
    public func close(_ number: Int? = nil) {
        if let handed, number == nil || handed.number == number { self.handed = nil }
    }

    /// The person does something else: a file that is loading is only loaded.
    func goesOn() {
        asks += 1
        waiting = nil
    }

    func begin(_ room: RoomModel) {
        self.room = room
        account.downloads.watch(id) { [weak self] in self?.ended($0) }
    }

    func end() {
        account.downloads.watch(id, nil)
        goesOn()
        close()
        if isOwner { account.downloads.close() }
    }

    private func load(_ file: MessageFile, _ next: Waiting) {
        waiting = next
        account.downloads.start(file) { [weak room] in room?.file(at: next.place) }
    }

    /// Of a download, whoever asked for it.
    private func ended(_ address: String) {
        room?.viewer?.ended(address)
        guard let waiting, let room else { return }
        guard let file = room.file(at: waiting.place) else {
            self.waiting = nil
            return
        }
        switch account.downloads.state(of: file) {
        case .running: break
        case .idle, .failed: self.waiting = nil
        case .there(let local):
            self.waiting = nil
            guard room.isBeforeEyes(viewer: waiting.viewer) else { return }
            switch waiting.wish {
            case .open: open(local, file, waiting.place)
            case .share: hand(local, file, waiting.place, .share)
            }
        }
    }

    private func open(_ local: LocalFile, _ file: MessageFile, _ place: FilePlace) {
        switch FileOpening.of(local.type) {
        case .viewer: room?.openPicture(place)
        case .video: show(.video(local), place)
        case .player: show(.player(local), place)
        case .system: hand(local, file, place, .system)
        case .share: hand(local, file, place, .share)
        }
    }

    private func show(_ how: HandedFile.How, _ place: FilePlace) {
        numbers += 1
        handed = HandedFile(number: numbers, place: place, how: how)
    }

    /// Makes the copy first. It is shown under the same conditions as a file that was loaded.
    private func hand(_ local: LocalFile, _ file: MessageFile, _ place: FilePlace, _ opening: FileOpening) {
        let name =
            if opening == .system, let type = local.type { CopyName.forSystem(file.name, type: type) } else {
                CopyName.of(file.name, type: local.type)
            }
        let viewer = room?.viewer?.number
        Task { [weak self, account, asks, log] in
            do {
                let copy = try await account.copies.make(local, as: name)
                guard let self, self.asks == asks, let room, room.isBeforeEyes(viewer: viewer) else {
                    return account.copies.remove(copy)
                }
                show(opening == .system ? .system(copy) : .share(copy), place)
            } catch {
                guard let self, self.asks == asks, (error as? FfiError) != .Cancelled else { return }
                log("file not copied: \(ErrorName.of(error))")
                room?.around.tell(Sentences.text(error))
            }
        }
    }
}

extension RoomFiles: CustomReflectable {
    /// `dump` would print the addresses.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
