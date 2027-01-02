import RustketCore

/// Nobody may write in the room any more: no request was made. The line in place of the field says why.
struct NotWritable: Error {}

/// The room does not ask this question any more: no request was made. The line says what holds now.
struct NotAsked: Error {}

/// A message of ours is still on its way in the room as it is now, or its keys load: no request was made. The core would
/// take a new message and send it after that one, but a retry it would send beside it (`OutLine`); while the keys load it
/// takes none.
struct NotYet: Error, Unprinted {
    let room: TimelineSnapshot
}

/// The one place that calls `RoomCalls.send`, `retrySend` and `writeUnencrypted`. Whether one may write and whether
/// the line is free is asked here once more, with nothing awaited between the answer and the call. To be run off the
/// main actor, by `CallTracker.run`: a snapshot copies every row.
enum SendCall {
    /// The row's id, and the room with it.
    static func send(
        _ message: Written, as newId: String?, on room: any RoomCalls
    ) async throws -> (id: String, after: TimelineSnapshot) {
        let now = try ask(room)
        guard now.onItsWay.isEmpty else { throw NotYet(room: now) }
        let id = try await room.send(
            message.text, quoting: message.quotes.map(\.id), alsoToRoom: message.alsoToRoom,
            onlyEncrypted: message.onlyEncrypted, id: newId)
        return (id, room.snapshot())
    }

    /// The room before and after the call. Nil: the message is on its way already.
    static func retry(
        _ id: String, onlyEncrypted: Bool, on room: any RoomCalls
    ) async throws -> (before: TimelineSnapshot, after: TimelineSnapshot)? {
        let now = try ask(room)
        if now.onItsWay.contains(id) { return nil }
        guard now.onItsWay.isEmpty else { throw NotYet(room: now) }
        try await room.retrySend(id, onlyEncrypted: onlyEncrypted)
        return (now, room.snapshot())
    }

    /// The person's yes to the question that stands in place of the field. The room after it.
    static func agree(_ why: UnencryptedReason, on room: any RoomCalls) async throws -> TimelineSnapshot {
        guard ComposerLine.of(room.snapshot().header) == .question(why) else { throw NotAsked() }
        try await room.writeUnencrypted(why)
        return room.snapshot()
    }

    private static func ask(_ room: any RoomCalls) throws -> TimelineSnapshot {
        let now = room.snapshot()
        switch ComposerLine.of(now.header) {
        case .field: return now
        case .held: throw NotYet(room: now)
        case .unknown, .question, .closed: throw NotWritable()
        }
    }
}

extension TimelineSnapshot {
    /// The messages of this phone that the server has not answered yet.
    var onItsWay: Set<String> { Set(rows.lazy.filter { $0.delivery == .sending }.map(\.id)) }

    /// Those that the core sends by itself, later.
    var waiting: Set<String> { Set(rows.lazy.filter(\.isWaiting).map(\.id)) }

    /// Nil: it is on its way or sent, or is not there.
    func unsent(_ id: String) -> MessageRow? { rows.first { $0.id == id && $0.isUnsent } }
}

extension MessageRow {
    var isFailed: Bool { if case .failed = delivery { true } else { false } }

    /// The core sends it by itself, later.
    var isWaiting: Bool { if case .waiting = delivery { true } else { false } }

    /// It is neither on its way nor sent: the person can send it or throw it away.
    var isUnsent: Bool { isFailed || isWaiting }
}
