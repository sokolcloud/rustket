import RustketCore

/// The room that a link names, on one workspace. Its values come from outside: never shown, never logged.
struct RoomRequest: Equatable, Sendable, Unprinted {
    let server: String
    let rid: String?
    /// The room's id or name in the link's path.
    let name: String?

    init(server: String, rid: String?, path: String?) {
        self.server = server
        self.rid = rid
        name = path.flatMap(linkRoom(path:))?.name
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
}
