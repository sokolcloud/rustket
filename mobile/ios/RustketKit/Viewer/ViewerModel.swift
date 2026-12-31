import Foundation
import Observation
import RustketCore

/// What the viewer shows around its picture.
public struct ViewerPlace: Equatable, Sendable, Unprinted {
    public fileprivate(set) var picture: ViewerPicture
    /// "3 of 12", once the oldest message is loaded.
    public fileprivate(set) var position: LocalizedText?
    /// What lies before the oldest loaded picture, when that is shown. Nil: another one, or nothing.
    public fileprivate(set) var older: OlderPictures?
    public fileprivate(set) var turns: Set<Turn> = []
    /// Its message was deleted, or nobody may see it any more.
    public fileprivate(set) var isGone = false
}

/// How the shown picture stands. The small one stays under each of these until the whole one is there.
public enum ViewerState: Equatable, Sendable, Unprinted {
    /// Also while a loaded file is made a picture. `FileWords` has the words for a download.
    case loading(DownloadState)
    /// `moves`: it is an animation, of which the first frame stands there.
    case there(moves: Bool)
    /// `ViewerModel.retry` tries again.
    case failed(DownloadFailure)
    /// Its file can still be shared.
    case notAPicture
    /// It is not loaded to be shown; its file can still be shared.
    case tooLarge
    case gone

    /// Nil: nothing is said, or the download has its own words.
    public var words: LocalizedText? {
        switch self {
        case .loading(.running(let done, _)) where done > 0: nil
        case .loading: L10n.mobile_viewer_loading
        case .there: nil
        case .failed(let failure): failure.text
        case .notAPicture: L10n.mobile_viewer_not_a_picture
        case .tooLarge: L10n.mobile_refusal_file_too_large
        case .gone: L10n.room_timeline_image_gone
        }
    }
}

/// A loaded file that is to be a picture in memory.
struct LargeWish: Equatable, Sendable, Unprinted {
    let place: FilePlace
    let file: LocalFile
}

/// What became of one.
enum LargeEnd: Equatable, Sendable {
    /// Nil: it stands still.
    case picture(MovingPicture?)
    case notAPicture
    /// The core has deleted its file.
    case fileIsGone
}

/// Makes the pictures and holds them. The first of `wishes` is the shown one's; what is not among them goes.
@MainActor
protocol LargeHolder: AnyObject {
    func hold(_ wishes: [LargeWish], shown: ViewerPicture)
    func close()
}

/// The viewer over a room: the picture that is shown, the way to its neighbours, and what is loaded for it. It ends with
/// the page under it, not with the message of its picture.
@MainActor
@Observable
public final class ViewerModel: Identifiable {
    private struct Holder {
        weak var one: (any LargeHolder)?
    }

    /// Nothing larger is loaded to be shown.
    static let most: UInt64 = 64 << 20
    /// Of a neighbour that nobody has asked for yet.
    static let mostAhead: UInt64 = 8 << 20
    /// The longer side of a picture, in pixels.
    public static let pixels = 4096

    /// Another one each time.
    public let number: Int
    public private(set) var place: ViewerPlace
    /// Why the file of the shown picture could not be shared, until the person does something.
    public private(set) var notShared: LocalizedText?

    /// What became of the shown one and its neighbour, and nothing of any other.
    private var ends: [FilePlace: (file: LocalFile, end: LargeEnd)] = [:]

    @ObservationIgnored private var walk: PictureWalk?
    /// Nil once closed.
    @ObservationIgnored private var downloads: Downloads?
    @ObservationIgnored let disk: any FileDisk
    /// The room's own way to older messages.
    @ObservationIgnored private let loadOlder: @MainActor () -> Void
    /// The file as its message has it now.
    @ObservationIgnored private let fresh: @MainActor (ViewerPicture) -> MessageFile?
    @ObservationIgnored private var holders: [Holder] = []
    /// What was asked for here, the shown one's first.
    @ObservationIgnored private var wanted: [MessageFile] = []
    /// The addresses that were asked for since the last step: one that somebody has cancelled does not begin by itself.
    @ObservationIgnored private var asked: Set<String> = []
    @ObservationIgnored private var isInFront = true
    /// The system wanted memory, and the person has done nothing here since.
    @ObservationIgnored private var isShort = false
    /// The file of the shown picture was asked for again, since it was gone from the disk.
    @ObservationIgnored private var hasAskedAgain = false

    /// `row`: nil, or without the picture: it is shown alone.
    init(
        number: Int, _ picture: ViewerPicture, in row: PictureRow?, downloads: Downloads, disk: any FileDisk,
        fresh: @escaping @MainActor (ViewerPicture) -> MessageFile?, loadOlder: @escaping @MainActor () -> Void
    ) {
        self.number = number
        self.downloads = downloads
        self.disk = disk
        self.fresh = fresh
        self.loadOlder = loadOlder
        walk = row.flatMap { PictureWalk($0, at: picture.place) }
        place = ViewerPlace(picture: walk?.shown ?? picture)
        place = placed()
        load(arrives: true)
    }

    public var picture: ViewerPicture { place.picture }

    public var state: ViewerState {
        if place.isGone { return .gone }
        guard let downloads else { return .loading(.idle) }
        let file = picture.file
        if Self.isTooLarge(file, downloads) { return .tooLarge }
        switch downloads.state(of: file) {
        case .there(let local):
            guard let known = ends[picture.place], known.file == local else { return .loading(.there(local)) }
            switch known.end {
            case .picture(let moving): return .there(moves: moving != nil)
            case .notAPicture: return .notAPicture
            case .fileIsGone: return .failed(DownloadFailure(FfiError.Storage(failure: .other)))
            }
        case .failed(let why): return .failed(why)
        case let state: return .loading(state)
        }
    }

    /// The frames of the shown picture, when it is there and moves; its file is `loaded`.
    public var moving: MovingPicture? {
        if case .there = state, case .picture(let moving)? = ends[picture.place]?.end { moving } else { nil }
    }

    /// The file of the shown picture, once it is there.
    public var loaded: LocalFile? {
        if !place.isGone, case .there(let local)? = downloads?.state(of: picture.file) { local } else { nil }
    }

    /// How the shown picture's file is being loaded, whoever has asked for it: also one that is too large to be shown.
    public var download: DownloadState { downloads?.state(of: picture.file) ?? .idle }

    /// What a finger draws in from that side. Nil: nothing, or a page that is not loaded.
    public func neighbour(_ way: Turn) -> ViewerPicture? { walk?.neighbour(way) }

    private static func isTooLarge(_ file: MessageFile, _ downloads: Downloads) -> Bool {
        if downloads.isOverLimit(file) { return true }
        // Loaded for somebody else, whatever its size.
        if case .there(let local) = downloads.state(of: file) { return local.bytes > most }
        return file.bytes.map { $0 > most } ?? false
    }

    // What the person does

    /// By a swipe, a button or VoiceOver. Older than the oldest loaded one: a page is asked for, and the step made when
    /// it is there.
    public func turn(_ way: Turn) {
        guard downloads != nil else { return }
        isShort = false
        act { $0.step(way) }
    }

    /// The person zooms, moves the picture or taps something else: a step that waits for a page is not made any more.
    public func stays() {
        forgetShare()
        walk?.stay()
        guard isShort else { return }
        isShort = false
        load()
    }

    /// The shown picture once more after a failure.
    public func retry() {
        guard case .failed = state else { return }
        walk?.stay()
        isShort = false
        arrives()
        load(arrives: true)
    }

    // What comes from the room and the app

    /// Its copy for the sheet could not be made.
    func notShared(_ why: LocalizedText, at place: FilePlace) {
        if downloads != nil, place == picture.place { notShared = why }
    }

    private func forgetShare() { if notShared != nil { notShared = nil } }

    /// The row as it is drawn now. `isGone`: the shown picture, for one that is shown alone.
    func follow(_ row: PictureRow, isGone: Bool) {
        guard downloads != nil else { return }
        guard walk == nil else { return act { $0.follow(row) } }
        if place.isGone != isGone { place.isGone = isGone }
        renew()
        load()
    }

    /// Of a download that has ended.
    func ended(_ address: String) {
        guard wanted.contains(where: { $0.address == address }) else { return }
        // The row that is drawn can be behind.
        renew()
        load()
    }

    /// Takes the file as the message has it now.
    private func renew() {
        guard !place.isGone, let file = fresh(picture), file != picture.file else { return }
        walk?.renew(file)
        place.picture = picture.with(file)
    }

    func scene(inFront: Bool) {
        guard isInFront != inFront else { return }
        isInFront = inFront
        if inFront { isShort = false }
        load()
    }

    /// The system wants memory: only the small picture stays, until the person does something here. One that is not there
    /// yet is still made.
    public func memoryIsShort() {
        if case .there = state { isShort = true }
        load()
    }

    /// The first one that lives is told what to make: a page can make a second one and throw either away.
    func hold(by holder: any LargeHolder) {
        guard downloads != nil else { return }
        holders.append(Holder(one: holder))
        load()
    }

    func holderHasGone() { load() }

    /// What is known of this file already.
    func end(of wish: LargeWish) -> LargeEnd? {
        ends[wish.place].flatMap { $0.file == wish.file ? $0.end : nil }
    }

    func made(_ wish: LargeWish, _ end: LargeEnd) {
        let own = [picture, aheadPicture()].compactMap { $0 }.first { $0.place == wish.place }
        guard let own, let downloads, downloads.state(of: own.file) == .there(wish.file) else { return }
        if end == .fileIsGone, wish.place == picture.place, !hasAskedAgain {
            hasAskedAgain = true
            downloads.look(picture.file, most: Self.most, fresh: freshFile(picture))
            // It is there and cannot be read: nothing is asked for.
            if downloads.state(of: picture.file) != .there(wish.file) { return }
        }
        ends[wish.place] = (wish.file, end)
        load()
    }

    /// The shown picture goes on loading: the row may have it soon.
    func close() {
        guard let downloads else { return }
        for file in wanted.dropFirst() { downloads.giveUp(file) }
        wanted = []
        walk = nil
        ends = [:]
        self.downloads = nil
        for holder in holders { holder.one?.close() }
        holders = []
    }

    // The way

    private func act(_ change: (inout PictureWalk) -> PictureWalk.Step) {
        guard var walk else { return }
        let step = change(&walk)
        self.walk = walk
        if step == .moved {
            isShort = false
            arrives()
        }
        set(placed())
        load(arrives: step == .moved)
        // As the list does that is scrolled up to its oldest message.
        if step == .load || step == .moved && walk.older == .more { loadOlder() }
    }

    /// Everything of the shown picture may be tried again.
    private func arrives() {
        forgetShare()
        hasAskedAgain = false
        asked = []
        if ends[picture.place]?.end == .fileIsGone { ends[picture.place] = nil }
    }

    private func placed() -> ViewerPlace {
        guard let walk else { return place }
        return ViewerPlace(
            picture: walk.shown,
            position: walk.position.map { L10n.room_timeline_image_place(all: "\($0.all)", n: "\($0.number)") },
            older: walk.older, turns: Set(Turn.allCases.filter(walk.can)), isGone: walk.isGone)
    }

    private func set(_ next: ViewerPlace) { if place != next { place = next } }

    // What is loaded

    private func freshFile(_ picture: ViewerPicture) -> Downloads.Fresh { { [fresh] in fresh(picture) } }

    /// `arrives`: the person has come to the picture, or asks for it again: one that has failed is tried again.
    private func load(arrives: Bool = false) {
        guard let downloads else { return }
        let ahead = aheadPicture()
        let now = (place.isGone ? [] : [picture.file]) + (ahead.map { [$0.file] } ?? [])
        for file in wanted where !now.contains(where: { $0.address == file.address }) { downloads.giveUp(file) }
        wanted = now
        if !place.isGone { ask(picture, isNew: arrives) }
        if let ahead { ask(ahead, isNew: false) }
        let near = [picture, ahead].compactMap { $0 }
        for place in ends.keys where !near.contains(where: { $0.place == place }) { ends[place] = nil }
        holders.removeAll { $0.one == nil }
        holders.first?.one?.hold(near.compactMap(wish), shown: picture)
    }

    private func ask(_ picture: ViewerPicture, isNew: Bool) {
        guard let downloads, isInFront, !Self.isTooLarge(picture.file, downloads) else { return }
        // Also when somebody else has asked for it, whose "Cancel" counts here too.
        let isFirst = asked.insert(picture.file.address).inserted
        switch downloads.state(of: picture.file) {
        case .idle where isFirst: break
        // The file may be gone from the disk.
        case .failed where isNew, .there where isNew: break
        default: return
        }
        downloads.look(picture.file, most: Self.most, fresh: freshFile(picture))
    }

    /// Only once the shown one is there, and only a small one.
    private func aheadPicture() -> ViewerPicture? {
        guard case .there = state, let next = walk?.ahead, let bytes = next.file.bytes, bytes <= Self.mostAhead else {
            return nil
        }
        return next
    }

    private func wish(_ picture: ViewerPicture) -> LargeWish? {
        guard isInFront, !isShort, let downloads, !Self.isTooLarge(picture.file, downloads),
            case .there(let local) = downloads.state(of: picture.file)
        else { return nil }
        // What is no picture is not tried again.
        if let known = ends[picture.place], known.file == local {
            guard case .picture = known.end else { return nil }
        }
        return LargeWish(place: picture.place, file: local)
    }
}

extension ViewerModel: CustomReflectable {
    /// `dump` would print the names.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
