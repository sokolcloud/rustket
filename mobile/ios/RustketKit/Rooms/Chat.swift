/// What a page shows: a room, or one of its threads. What is typed, sent, left or seen there is its own. What belongs
/// to the room itself, such as its rights, its encryption, its end and its row in the list, goes by `rid`.
public struct Chat: Hashable, Sendable, Unprinted {
    public let rid: String
    /// The id of the message that the thread hangs on; nil: the room itself.
    public let thread: String?

    public init(rid: String, thread: String? = nil) {
        self.rid = rid
        self.thread = thread
    }

    /// Of a thread the one that it belongs to.
    var room: Chat { Chat(rid: rid) }
}
