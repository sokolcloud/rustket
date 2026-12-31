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
        /// A sound that its message does not call one, so that its row has no player: a page with one.
        case player(LocalFile)
        /// Only `HandedFile.words`, and "Share": `RoomFiles.share` closes this one.
        case unreadable
    }

    /// Of what cannot be shown.
    enum Fault: Hashable, CaseIterable, Sendable { case file, film }

    /// Another one each time.
    public let number: Int
    public let place: FilePlace
    public let how: How
    /// The sender's name of the file without what could make it look like another one, for a bar.
    public let title: String

    /// What is said in place of the file.
    public var words: LocalizedText? {
        switch how == .unreadable ? fault : nil {
        case .file?: L10n.mobile_viewer_not_a_picture
        case .film?: L10n.mobile_video_unplayable
        case nil: nil
        }
    }

    var fault = Fault.file

    fileprivate var copy: URL? {
        switch how {
        case .system(let copy), .share(let copy): copy
        case .video, .player, .unreadable: nil
        }
    }
}

/// What is to be told by ear.
public enum FileSaid: Equatable, Sendable, Unprinted {
    /// It loads for longer than a moment: `FileWords.progress`.
    case loading(DownloadState)
    case sentence(LocalizedText)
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
            if let oldValue, oldValue != handed, case .player = oldValue.how { sounds.stop(page: id) }
            if handed == nil { isComing = false }
            if oldValue != handed { room?.coverChanged() }
        }
    }

    /// Told what the person's own tap has come to, where nothing else tells it by ear.
    @ObservationIgnored public var says: @MainActor (FileSaid) -> Void = { _ in }

    /// So long a file loads without a word.
    static let quiet = Duration.seconds(1)

    @ObservationIgnored weak var room: RoomModel?
    @ObservationIgnored let account: AccountFiles
    @ObservationIgnored private let isOwner: Bool
    @ObservationIgnored private let log: @Sendable (String) -> Void
    private var waiting: Waiting? { didSet { if waiting == nil { slow?.cancel() } } }
    /// Until it is told that the file is still loading.
    @ObservationIgnored private var slow: Task<Void, Never>?
    /// Is being looked into, or copied.
    private var preparing: (place: FilePlace, wish: Wish)?
    /// `handed` lies over the messages, and its page is not there yet: the system may read the file first.
    private var isComing = false
    /// Grows with each thing that the person does: what was to be opened before that is not opened any more.
    @ObservationIgnored private var asks = 0
    @ObservationIgnored private var numbers = 0
    /// The sound of a message that is there or was, and when that was sent.
    @ObservationIgnored private var playing: (file: MessageFile, atMs: Int64?)?
    @ObservationIgnored private let id = UUID()

    /// `own`: for a room without an account's model; they end with it.
    init(_ account: AccountFiles?, or own: () -> AccountFiles, log: @escaping @Sendable (String) -> Void) {
        self.account = account ?? own()
        isOwner = account == nil
        self.log = log
    }

    /// Whoever reads it is drawn anew with this download and with no other.
    public func state(of file: MessageFile) -> DownloadState { account.downloads.state(of: file) }

    /// Where a file of the drawn rows stands. By a person's tap on its line. What becomes of it is said back. A picture
    /// has `PictureTap` and `RoomModel.openPicture`.
    @discardableResult
    public func tap(_ place: FilePlace) -> FileTap {
        guard let room, !room.saysGone(place), let file = room.file(at: place) else { return .none }
        let wasPreparing = isPreparing(place)
        room.acts()
        if wasPreparing {
            close()
            says(.sentence(L10n.mobile_error_cancelled))
            return .cancel
        }
        let downloads = account.downloads
        let state = downloads.state(of: file)
        let tap = FileTap.on(file.kind, hasAddress: file.hasAddress, state, isThere: downloads.isThere(file))
        switch tap {
        case .none: break
        case .audio: play(file, place, state)
        case .cancel: cancel(file)
        case .download: load(Waiting(place: place, file: file, wish: .open, viewer: room.viewer?.number))
        case .openFile, .openVideo: if case .there(let local) = state { open(local, file, place) }
        }
        return tap
    }

    private func cancel(_ file: MessageFile) {
        account.downloads.cancel(file)
        says(.sentence(L10n.mobile_error_cancelled))
    }

    // The sounds

    private var sounds: SoundModel { account.sounds }

    private func track(_ place: FilePlace) -> SoundModel.Track {
        SoundModel.Track(account: account.id, page: id, place: place)
    }

    private func play(_ file: MessageFile, _ place: FilePlace, _ state: DownloadState) {
        if sounds.toggle(track(place)) { return }
        if case .running = state { return cancel(file) }
        // Already while this one loads.
        sounds.stop()
        if case .there(let local) = state, account.downloads.isThere(file) {
            open(local, file, place)
        } else {
            load(Waiting(place: place, file: file, wish: .open, viewer: nil))
        }
    }

    private func start(_ local: LocalFile, _ file: MessageFile?, _ place: FilePlace) {
        playing = file.map { ($0, room?.time(of: place.message)) }
        sounds.start(track(place), local) { [weak self] in self?.says(.sentence(SoundModel.words)) }
    }

    /// How the sound at this place stands. Nil: it has not been started, or another one has been since.
    public func sound(at place: FilePlace) -> SoundModel.Phase? { sounds.phase(of: track(place)) }

    /// In seconds; nil: not known, or the sound is not open.
    public func length(at place: FilePlace) -> Double? { sound(at: place) == nil ? nil : sounds.length }

    /// In seconds. It is read anew after a step; while the sound plays whoever shows it asks again and again.
    public func position(at place: FilePlace) -> Double { sound(at: place) == nil ? 0 : sounds.position }

    public func seek(at place: FilePlace, to seconds: Double) { sounds.seek(track(place), to: seconds) }

    /// Of the page of a sound (`HandedFile.How.player`).
    public func playHanded() {
        guard let handed, case .player(let local) = handed.how, !sounds.toggle(track(handed.place)) else { return }
        start(local, nil, handed.place)
    }

    /// With each timeline: the player goes with its row, whose number can change with an edit.
    func rowsChanged() {
        guard let track = sounds.track, track.page == id, let playing, let room else { return }
        let place = track.place
        if let row = room.newest?.row(place.message) {
            guard let now = room.file(like: playing.file, at: place), row.attachments.indices.contains(now.number)
            else { return sounds.stop() }
            sounds.moves(to: now.number)
        } else if room.isDeleted(place.message, atMs: playing.atMs) {
            sounds.stop()
        }
    }

    /// Another page lies over the room, or it goes.
    func leaves() {
        goesOn()
        sounds.stop(page: id)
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
        preparing.map { $0.wish == .share && $0.place == place } == true
            || waiting.map { $0.wish == .share && $0.place == place } == true
    }

    /// The file is there and what shows it is not: a tap ends that as it ends a download.
    public func isPreparing(_ place: FilePlace) -> Bool {
        preparing?.place == place || isComing && handed?.place == place
    }

    /// The page or the sheet of this one is on screen.
    public func hasCome(_ number: Int) { if handed?.number == number, isComing { isComing = false } }

    /// The page or the sheet of this one has gone. Nil: whichever is there.
    public func close(_ number: Int? = nil) {
        if let handed, number == nil || handed.number == number { self.handed = nil }
    }

    /// The film that is shown breaks off.
    public func fails(_ number: Int) {
        guard let handed, handed.number == number, case .video = handed.how else { return }
        numbers += 1
        self.handed = HandedFile(
            number: numbers, place: handed.place, how: .unreadable, title: handed.title, fault: .film)
    }

    /// The person does something else: a file that is loading is only loaded.
    func goesOn() {
        asks += 1
        (waiting, preparing) = (nil, nil)
    }

    func begin(_ room: RoomModel) {
        self.room = room
        account.downloads.watch(id) { [weak self] in self?.ended($0) }
    }

    func end() {
        account.downloads.watch(id, nil)
        leaves()
        close()
        if isOwner { account.downloads.close() }
    }

    private func load(_ next: Waiting) {
        waiting = next
        account.downloads.start(next.file) { [weak room] in room?.file(like: next.file, at: next.place) }
        // The viewer tells its own.
        guard next.viewer == nil, let clock = room?.around.clock else { return }
        let asks = asks
        slow?.cancel()
        slow = Task { [weak self] in
            do { try await clock.wait(clock.now().advanced(by: Self.quiet)) } catch { return }
            guard let self, self.asks == asks, let waiting, waiting.place == next.place else { return }
            let state = account.downloads.state(of: waiting.file)
            if case .running = state { says(.loading(state)) }
        }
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
        case .idle: self.waiting = nil
        case .failed(let failure):
            self.waiting = nil
            if waiting.viewer == nil { says(.sentence(failure.text)) }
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
        preparing = (place, wish)
        Task { [weak self, account, asks, log] in
            defer { if self?.asks == asks { self?.preparing = nil } }
            do {
                let opening = wish == .share ? .share : try await FileOpening.of(local, on: account.disk)
                if opening == .player, file.kind == .audio {
                    guard let self, self.asks == asks, let room, room.isBeforeEyes(viewer: viewer, place, file) else {
                        return
                    }
                    return start(local, file, place)
                }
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
                let next = HandedFile(
                    number: (self?.numbers ?? 0) + 1, place: place, how: how, title: title,
                    fault: FileOpening.of(local.type) == .video ? .film : .file)
                guard let self, self.asks == asks, let room, room.isBeforeEyes(viewer: viewer, place, file) else {
                    if let copy = next.copy { account.copies.remove(copy) }
                    return
                }
                numbers = next.number
                isComing = viewer == nil
                if case .video = how { sounds.stop() }
                handed = next
                if case .player = how { playHanded() }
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
