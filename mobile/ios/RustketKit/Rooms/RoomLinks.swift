import RustketCore

/// The room that a link names, on one workspace. Its values come from outside: never shown, never logged.
struct RoomRequest: Equatable, Sendable, Unprinted {
    let server: String
    let rid: String?
    /// The room's id or name in the link's path.
    let name: String?
    /// The message to go on to.
    let message: String?
    /// What the server is asked for when the list lacks the room; nil: nothing can be asked.
    let asked: AskedRoom?

    init(server: String, rid: String?, path: String?, message: String? = nil) {
        self.server = server
        self.rid = rid
        self.message = message
        let room = path.flatMap(linkRoom(path:))
        name = room?.name
        asked = rid.flatMap { $0.isEmpty ? nil : .id($0) } ?? room?.target.flatMap(AskedRoom.init)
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

    /// By the id; else the path's word as an id, as the room's own name, as the name that is shown. `loaded`:
    /// a room that is missing in the list is not there.
    static func decide(_ request: RoomRequest, list: RoomListSnapshot, loaded: Bool, signedIn: Bool) -> Answer {
        guard signedIn, SpokenRules.said(list.filter) == nil else { return .wait }
        if let row = request.rid.flatMap(list.sections.row) { return .open(row) }
        if let name = request.name {
            let rows = list.sections.lazy.flatMap(\.rooms)
            let row =
                list.sections.row(name) ?? rows.first { $0.roomName == name } ?? rows.first { $0.name == name }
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
