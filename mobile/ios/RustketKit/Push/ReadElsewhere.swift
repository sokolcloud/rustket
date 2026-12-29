import RustketCore

/// Whether a room's notifications go because the room was read on another device, as Android has it
/// (`mobile/rules/read-elsewhere.json`). That of an unread message must never go: in doubt all of them stay. Only the
/// server's own times are compared, never the phone's.
enum ReadElsewhere {
    struct Room: Hashable, Unprinted {
        let server: String
        let rid: String
    }

    /// Until when each room that is read was read, by its id: only of a list that holds what the server has now and
    /// hides no room.
    static func readUpTo(_ list: RoomListSnapshot) -> [String: Int64] {
        guard list.caughtUp, list.filter.isEmpty else { return [:] }
        return list.sections.reduce(into: [:]) { times, section in
            for row in section.rooms { times[row.rid] = readUpTo(row) }
        }
    }

    /// A message later than the last reading is unread also where the server counts nothing, except the person's own:
    /// a reply of theirs that is sent to the channel too does not move the reading.
    private static func readUpTo(_ row: RoomRow) -> Int64? {
        guard row.read, let seen = row.lastSeenMs, let newest = row.lastMessageMs, newest <= seen || row.lastMessageOwn
        else { return nil }
        return seen
    }

    /// Whether a room was read until later than was known, or was not known as read.
    static func isFurther(_ next: [String: Int64], than known: [String: Int64]) -> Bool {
        next.contains { rid, time in known[rid].map { time > $0 } ?? true }
    }

    /// The room that a notification stands for. Nil: none, or it is of a known thread, which says nothing of the room.
    static func room(of note: PushNote) -> Room? {
        guard note.threadId == nil, let server = note.accountId, let rid = note.roomId else { return nil }
        return Room(server: server, rid: rid)
    }

    /// The rooms whose notifications go; `notes`: all that are there. Of a room all go or none.
    static func rooms(of notes: [PushNote], accounts: [PushAccount]) -> Set<Room> {
        let times = accounts.reduce(into: [:]) { $0[$1.id] = $1.list.readUpTo }
        var (all, staying): (Set<Room>, Set<Room>) = ([], [])
        for note in notes {
            guard let room = room(of: note) else { continue }
            all.insert(room)
            if !isRead(note, upTo: times[room.server]?[room.rid]) { staying.insert(room) }
        }
        return all.subtracting(staying)
    }

    private static func isRead(_ note: PushNote, upTo time: Int64?) -> Bool {
        guard note.kind == .message, !note.call, !note.inThread, let sent = note.sentMs, let time else { return false }
        return sent <= time
    }
}
