import RustketCore

/// What lies before the oldest picture of a row.
public enum OlderPictures: Hashable, CaseIterable, Sendable {
    /// The row is whole.
    case nothing
    /// Pages that are not loaded.
    case more
    case loading
    /// The last page could not be loaded; asking again is possible.
    case failed

    /// What the viewer says at its oldest picture.
    public var words: LocalizedText? {
        switch self {
        case .nothing, .more: nil
        case .loading: L10n.room_timeline_loading_older
        case .failed: L10n.room_timeline_history_failed
        }
    }
}

/// Older stands to the left, where the writing goes from right to left too.
public enum Turn: Hashable, CaseIterable, Sendable {
    case older
    case newer
}

/// A picture that the viewer can show.
public struct ViewerPicture: Equatable, Sendable, Unprinted {
    public let place: FilePlace
    /// The file's name, or what kind of file it is; `details`: "121 KB · PNG".
    public let title: String
    public let details: String?
    let file: MessageFile
    /// As it stands in the row; nil for one that has no place there.
    let look: PictureLook?
    let atMs: Int64

    func with(_ file: MessageFile) -> ViewerPicture {
        ViewerPicture(place: place, title: title, details: details, file: file, look: look, atMs: atMs)
    }
}

/// The pictures that the viewer goes along, oldest first.
struct PictureRow: Equatable, Sendable, Unprinted {
    let pictures: [ViewerPicture]
    let older: OlderPictures
    /// Where an older page comes in: in a thread after the pictures of its parent.
    var gap = 0
    /// The time from which on the messages are loaded; nil when all are.
    var fromMs: Int64?

    func index(of place: FilePlace) -> Int? { pictures.firstIndex { $0.place == place } }

    /// The pictures that stand in a message itself: none in a quote, and none that is no picture or has no whole file.
    static func pictures(of face: RowFace, in message: String, atMs: Int64) -> [ViewerPicture] {
        all(of: face, in: message, atMs: atMs, quoted: false)
            .filter { $0.look?.original != nil && $0.file.hasAddress }
    }

    /// One of a message, wherever it stands there: also in a quote, or a file that is a picture by the server's type.
    static func picture(_ place: FilePlace, of face: RowFace, atMs: Int64) -> ViewerPicture? {
        all(of: face, in: place.message, atMs: atMs, quoted: true)
            .first { $0.place == place && $0.file.hasAddress }
    }

    private static func all(of face: RowFace, in message: String, atMs: Int64, quoted: Bool) -> [ViewerPicture] {
        func walk(_ nodes: [AttachmentNode]) -> [ViewerPicture] {
            nodes.flatMap { node -> [ViewerPicture] in
                var found: [ViewerPicture] = []
                switch node.look {
                case .quote? where !quoted: return []
                case .file(let look)?:
                    if let file = look.file {
                        found.append(
                            ViewerPicture(
                                place: FilePlace(message: message, number: file.number), title: look.title,
                                details: look.details, file: file, look: look.picture, atMs: atMs))
                    }
                case .quote?, .card?, .removed?, nil: break
                }
                return found + walk(node.children)
            }
        }
        return face.parts.flatMap { part -> [ViewerPicture] in
            if case .attachments(let nodes) = part { return walk(nodes) } else { return [] }
        }
    }
}

/// The person's place among the pictures while the row changes under them.
struct PictureWalk: Unprinted {
    enum Step: Equatable {
        /// Another picture is shown.
        case moved
        /// The next older page is to be asked for.
        case load
        /// There is nothing that way, or the page is on its way.
        case stays
    }

    private enum Stand { case isIn, gone, unloaded }

    private struct Twin: Hashable {
        let message: String
        let address: Substring

        init(_ picture: ViewerPicture) {
            (message, address) = (picture.place.message, picture.file.plainAddress)
        }
    }

    private enum Wait { case none, asked, loading }

    private(set) var shown: ViewerPicture
    private var row: PictureRow
    /// Where the shown one stands; without it the first one after it.
    private var at: Int
    private var stand = Stand.isIn
    /// Those of the same time, of its own message first of all, that stood before it when it was last in the row.
    private var twins: Set<Twin> = []
    /// A step to an older picture that waits for its page.
    private var wait = Wait.none
    /// Of the last step.
    private var way: Turn?

    /// Nil: `place` is not in the row, and is shown alone.
    init?(_ row: PictureRow, at place: FilePlace) {
        guard let at = row.index(of: place) else { return nil }
        (self.row, self.at, shown) = (row, at, row.pictures[at])
    }

    /// Deleted, or not to be seen any more.
    var isGone: Bool { stand == .gone }

    /// What lies beyond the oldest loaded picture, when that is the shown one.
    var older: OlderPictures? { isAtGap ? row.older : nil }

    private var isAtGap: Bool { at == row.gap && row.older != .nothing }

    private func next(_ way: Turn) -> Int? {
        // One that is gone has the one after it in its place.
        let next = way == .older ? at - 1 : stand == .isIn ? at + 1 : at
        return row.pictures.indices.contains(next) ? next : nil
    }

    /// The picture of the next step that way, when it is loaded.
    func neighbour(_ way: Turn) -> ViewerPicture? { next(way).map { row.pictures[$0] } }

    func can(_ way: Turn) -> Bool { next(way) != nil || way == .older && isAtGap }

    /// Which of how many, once all are known.
    var position: (number: Int, all: Int)? {
        row.older == .nothing && stand == .isIn && row.pictures.count > 1 ? (at + 1, row.pictures.count) : nil
    }

    /// A step further on the way taken: the only one that may be loaded beforehand.
    var ahead: ViewerPicture? { way.flatMap(neighbour) }

    mutating func step(_ way: Turn) -> Step {
        wait = .none
        guard way == .older, isAtGap else { return go(way) }
        wait = row.older == .loading ? .loading : .asked
        return wait == .asked ? .load : .stays
    }

    /// The shown one has another address, with a new key.
    mutating func renew(_ file: MessageFile) { shown = shown.with(file) }

    /// The person does something else: a step that waits is not made any more.
    mutating func stay() { wait = .none }

    private mutating func go(_ way: Turn) -> Step {
        guard let next = next(way) else { return .stays }
        (at, shown, stand, self.way) = (next, row.pictures[next], .isIn, way)
        return .moved
    }

    /// The row as it is now. The shown picture stays, wherever it stands; a step that waited for a page is made with it.
    mutating func follow(_ now: PictureRow) -> Step {
        if let place = Self.place(of: shown, in: now) {
            (at, shown, stand) = (place, now.pictures[place], .isIn)
        } else {
            if stand == .isIn {
                twins = Set(row.pictures[..<at].filter { $0.atMs == shown.atMs }.map(Twin.init))
            }
            // By its time alone: its neighbours can have gone with it.
            at = now.pictures.indices.dropFirst(now.gap).first { isAfter(now.pictures[$0]) } ?? now.pictures.count
            // Its part of the history may only not be loaded any more.
            stand = now.fromMs.map { shown.atMs < $0 } == true ? .unloaded : .gone
        }
        let was = row.older
        row = now
        return goesOn(was)
    }

    private mutating func goesOn(_ was: OlderPictures) -> Step {
        guard wait != .none else { return .stays }
        if isAtGap {
            if row.older == .loading {
                wait = .loading
                return .stays
            }
            // Not asked for yet when this row was made.
            if wait == .asked, row.older == was { return .stays }
        }
        wait = .none
        // Not one picture on the page, or no page.
        return isAtGap ? .stays : go(.older)
    }

    private func isAfter(_ picture: ViewerPicture) -> Bool {
        picture.atMs > shown.atMs || picture.atMs == shown.atMs && !twins.contains(Twin(picture))
    }

    /// An edit can give the same file another number in its message, and another file its number.
    private static func place(of shown: ViewerPicture, in row: PictureRow) -> Int? {
        func isShown(_ picture: ViewerPicture) -> Bool {
            picture.place.message == shown.place.message && picture.file.isSame(as: shown.file)
        }
        return row.pictures.firstIndex { $0.place == shown.place && isShown($0) }
            ?? row.pictures.firstIndex(where: isShown)
    }
}
