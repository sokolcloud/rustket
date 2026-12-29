import RustketCore

extension AppModel {
    /// "Mark unread" of a message in the room on top: the page goes at once, without the answer.
    public func markUnread(_ id: String, in chat: Chat) {
        guard let path = navigator.path, path.places.last == .chat(chat),
            openRooms.model(chat)?.markUnread(id) == true
        else { return }
        setPath(path.places.dropLast(), for: path.server)
    }
}
