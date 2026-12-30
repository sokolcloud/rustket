import RustketCore

/// Who tells that a reply was not sent which the room shows too: its thread, or the room once it was tried again there,
/// so that it is told once. One for the account.
@MainActor
final class ReplyTellers {
    private var ofRooms: Set<String> = []

    /// The person has tried it again in `page`.
    func tried(_ id: String, in page: TimelineSnapshot) {
        if page.thread == nil { ofRooms.insert(id) } else { ofRooms.remove(id) }
    }

    func tells(_ row: MessageRow, in page: TimelineSnapshot) -> Bool {
        row.tmid == nil || (page.thread == nil) == ofRooms.contains(row.id)
    }
}

extension ReplyTellers: CustomReflectable {
    /// `dump` would print ids of messages.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
