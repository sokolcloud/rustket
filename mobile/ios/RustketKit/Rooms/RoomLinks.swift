import RustketCore

/// The room or the thread that a link or a notification names, on one workspace. Its values come from outside: never
/// shown, never logged.
struct RoomRequest: Equatable, Sendable, Unprinted {
    let server: String
    /// Nil: only the path says which room it is.
    let chat: Chat?
    /// The room's id or name in the link's path.
    let name: String?
    /// What the path says that it is; nil: nothing that has rooms.
    let kind: PathKind?
    /// The message to go on to.
    let message: String?
    /// What the server is asked for when the list lacks the room; nil: nothing can be asked.
    let asked: AskedRoom?
    /// Of a notification: whoever has the phone's address for them can write one, so the server is never asked for its
    /// room, and it is waited for in the list alone.
    let isFromList: Bool
    /// A page that was open stays while the room is looked for (`AppModel.keepsPage`).
    var isUnderPage = false

    init(server: String, rid: String?, thread: String? = nil, path: String?, message: String? = nil) {
        self.server = server
        chat = rid.map { Chat(rid: $0, thread: thread) }
        self.message = message
        let room = path.flatMap(linkRoom(path:))
        name = room?.name
        kind = path.flatMap(PathKind.init(path:))
        asked = rid.flatMap { $0.isEmpty ? nil : .id($0) } ?? room?.target.flatMap(AskedRoom.init)
        isFromList = false
    }

    /// The room of a notification, or the thread there.
    init(server: String, room: String, thread: String? = nil) {
        self.server = server
        chat = Chat(rid: room, thread: thread)
        (name, kind, message, asked) = (nil, nil, nil, nil)
        isFromList = true
    }

    /// Where it leads once its room is found.
    func chat(in rid: String) -> Chat { Chat(rid: rid, thread: chat?.thread) }
}

/// The first segment of a room's path.
enum PathKind: String {
    case channel, group, direct, live

    /// Read as the facade reads the rest of it (`linkRoom`), to which slashes before it say nothing.
    init?(path: String) {
        self.init(rawValue: String(path.unicodeScalars.drop { $0 == "/" }.prefix { $0 != "/" }))
    }

    /// Whether such a path can name a room of `kind`. A channel may have become a private group since.
    func names(_ kind: RoomKind) -> Bool {
        switch kind {
        case .channel, .private, .team, .discussion: return self == .channel || self == .group
        case .direct, .groupDirect: return self == .direct
        case .omnichannel: return self == .live
        }
    }

    /// Whether a room of `kind` has a name for a path beside its id.
    static func hasName(_ kind: RoomKind) -> Bool {
        switch kind {
        case .groupDirect, .omnichannel: return false
        case .channel, .private, .team, .discussion, .direct: return true
        }
    }
}

enum RoomLinks {
    enum Answer: Equatable, Sendable, Unprinted {
        /// Nobody is signed in, or it is not the whole list yet.
        case wait
        case open(RoomRow)
        /// The whole list has loaded without it.
        case notFound
    }

    /// By the id; else, of the rooms that the path can name, by its word as an id, then as the room's own name:
    /// never by the name that is shown, which anybody can give a room. `loaded`: a room that is missing in the list
    /// is not there.
    static func decide(_ request: RoomRequest, list: RoomListSnapshot, loaded: Bool, signedIn: Bool) -> Answer {
        guard signedIn, SpokenRules.said(list.filter) == nil else { return .wait }
        if let row = request.chat.flatMap({ list.sections.row($0.rid) }) { return .open(row) }
        if let name = request.name, let kind = request.kind {
            let rows = list.sections.lazy.flatMap(\.rooms).filter { kind.names($0.kind) }
            // To Swift two names are equal that are written with other characters: another room can have the other one.
            let row =
                rows.first { $0.rid == name }
                ?? rows.first { PathKind.hasName($0.kind) && $0.roomName.utf8.elementsEqual(name.utf8) }
            if let row { return .open(row) }
        }
        return loaded ? .notFound : .wait
    }

    /// Why the server's room did not open; nil: nothing is to be said.
    static func sentence(unopened error: any Error) -> LocalizedText? {
        guard Sentences.worthTelling(error) else { return nil }
        if case .unknownRoom? = (error as? FfiError)?.info().kind { return L10n.mobile_link_room_not_found }
        return L10n.mobile_room_open_failed(error: Sentences.inRoom(error))
    }
}
