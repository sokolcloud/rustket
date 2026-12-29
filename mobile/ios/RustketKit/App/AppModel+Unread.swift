import RustketCore

extension AppModel {
    /// "Mark unread" of a message in the room on top: the page goes at once, without the answer.
    public func markUnread(_ id: String, in rid: String) {
        guard let path = navigator.path, path.places.last == .room(rid: rid),
            openRooms.model(rid)?.markUnread(id) == true
        else { return }
        setPath(path.places.dropLast(), for: path.server)
    }
}
