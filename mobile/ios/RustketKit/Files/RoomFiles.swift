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
        /// Only `HandedFile.words`, and "Share": `RoomFiles.share` closes this one.
        case unreadable
    }

    /// Another one each time.
    public let number: Int
    public let place: FilePlace
    public let how: How
    /// The sender's name of the file without what could make it look like another one, for a bar.
    public let title: String

    /// What is said in place of the file.
    public var words: LocalizedText? { how == .unreadable ? L10n.mobile_viewer_not_a_picture : nil }

    fileprivate var copy: URL? {
        switch how {
        case .system(let copy), .share(let copy): copy
        case .video, .player, .unreadable: nil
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
        var file: MessageFile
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
    private var waiting: Waiting?
    /// Is being copied for the sheet.
    private var copying: FilePlace?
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
        case .download: load(Waiting(place: place, file: file, wish: .open, viewer: room.viewer?.number))
        case .openFile, .openVideo: if case .there(let local) = state { open(local, file, place) }
        }
        return tap
    }

    /// "Share", of a row, in the viewer or for a file that cannot be shown: loads the file first, whatever its size. The
    /// picture of the viewer is its own file, also when its message is not loaded any more.
    public func share(_ place: FilePlace) {
        guard let room, !room.saysGone(place) else { return }
        let shown = room.viewer?.place.picture.place == place ? room.viewer?.place : nil
        guard shown?.isGone != true, let file = shown?.picture.file ?? room.file(at: place), file.hasAddress else {
            return
        }
        if handed?.how == .unreadable { close() }
        room.acts()
        let downloads = account.downloads
        if downloads.isThere(file), case .there(let local) = downloads.state(of: file) {
            hand(local, file, place, .share)
        } else {
            load(Waiting(place: place, file: file, wish: .share, viewer: room.viewer?.number))
        }
    }

    /// This one was asked for, and its sheet is still to come: the file is loaded or copied for it.
    public func isSharing(_ place: FilePlace) -> Bool {
        copying == place || waiting.map { $0.wish == .share && $0.place == place } == true
    }

    /// The page or the sheet of this one has gone. Nil: whichever is there.
    public func close(_ number: Int? = nil) {
        if let handed, number == nil || handed.number == number { self.handed = nil }
    }

    /// The person does something else: a file that is loading is only loaded.
    func goesOn() {
        asks += 1
        (waiting, copying) = (nil, nil)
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

    private func load(_ next: Waiting) {
        waiting = next
        account.downloads.start(next.file) { [weak room] in room?.file(like: next.file, at: next.place) }
    }

    /// Of a download, whoever asked for it.
    private func ended(_ address: String) {
        room?.viewer?.ended(address)
        guard var waiting, let room else { return }
        let downloads = account.downloads
        let now = room.file(like: waiting.file, at: waiting.place)
        if downloads.state(of: waiting.file) == .idle, let now {
            // Its key was gone: it is loaded under the address that has one.
            waiting.file = now
            self.waiting = waiting
        }
        switch downloads.state(of: waiting.file) {
        case .running: break
        case .idle, .failed: self.waiting = nil
        case .there(let local):
            self.waiting = nil
            // A row that has gone meanwhile opens nothing.
            guard waiting.viewer != nil || now != nil,
                room.isBeforeEyes(viewer: waiting.viewer, waiting.place, waiting.file)
            else { return }
            switch waiting.wish {
            case .open: open(local, waiting.file, waiting.place)
            case .share: hand(local, waiting.file, waiting.place, .share)
            }
        }
    }

    private func open(_ local: LocalFile, _ file: MessageFile, _ place: FilePlace) {
        if FileOpening.of(local.type) == .viewer { room?.openPicture(place) } else { hand(local, file, place, .open) }
    }

    /// Looks into the file and makes the copy first. It is shown under the same conditions as a file that was loaded.
    private func hand(_ local: LocalFile, _ file: MessageFile, _ place: FilePlace, _ wish: Wish) {
        let title = CopyName.of(file.name, type: local.type)
        let viewer = room?.viewer?.number
        if wish == .share { copying = place }
        Task { [weak self, account, asks, log] in
            defer { if self?.asks == asks { self?.copying = nil } }
            do {
                let opening = wish == .share ? .share : try await FileOpening.of(local, on: account.disk)
                let how: HandedFile.How
                switch opening {
                case .system:
                    let name = local.type.map { CopyName.forSystem(file.name, type: $0) } ?? title
                    how = .system(try await account.copies.make(local, as: name))
                case .share, .viewer: how = .share(try await account.copies.make(local, as: title))
                case .video: how = .video(local)
                case .player: how = .player(local)
                case .unreadable: how = .unreadable
                }
                let next = HandedFile(number: (self?.numbers ?? 0) + 1, place: place, how: how, title: title)
                guard let self, self.asks == asks, let room, room.isBeforeEyes(viewer: viewer, place, file) else {
                    if let copy = next.copy { account.copies.remove(copy) }
                    return
                }
                numbers = next.number
                handed = next
            } catch {
                guard let self, self.asks == asks, (error as? FfiError) != .Cancelled else { return }
                log("file not copied: \(ErrorName.of(error))")
                // The messages of the app wait while the viewer is there: it says so itself. Closed since, nobody waits.
                if viewer == nil {
                    room?.around.tell(Sentences.text(error))
                } else if let shown = room?.viewer, shown.number == viewer {
                    shown.notShared(Sentences.text(error), at: place)
                }
            }
        }
    }
}

extension RoomFiles: CustomReflectable {
    /// `dump` would print the addresses.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
