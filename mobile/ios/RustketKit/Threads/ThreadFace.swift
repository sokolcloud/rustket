import RustketCore

/// What the bar of a thread's page shows of it.
public struct ThreadFace: Equatable, Sendable, Unprinted {
    /// The parent's first line, or what stands for it.
    public let title: LocalizedText
    /// "3 replies".
    public let replies: LocalizedText
    let following: FollowState?

    init(_ info: ThreadInfo) {
        title = info.title
        replies = L10n.room_panel_thread_replies(count: Int64(clamping: info.replies))
        following = info.following
    }
}

/// What stands in place of a thread's first message.
public enum ThreadParent: Equatable, Sendable, Unprinted {
    case loading
    /// The sentence of the error; "Retry" belongs to it, `RoomModel.loadOlder()`.
    case failed(LocalizedText)

    var isFailed: Bool { if case .failed = self { true } else { false } }

    /// Nil: the message itself is there, or it is one that the room hides, for which the core gives none and no error.
    static func of(_ timeline: TimelineSnapshot) -> ThreadParent? {
        guard let thread = timeline.thread, thread.parent == nil else { return nil }
        if let error = thread.parentError { return .failed(Sentences.inRoom(error)) }
        return timeline.firstPageLoaded && isKnown(thread, in: timeline.header) ? nil : .loading
    }

    /// The core has the message and does not show it. While it is asked for, also once more after a failure, there is no
    /// error either, but nobody knows whether the person follows it; of one that is removed the title says so.
    private static func isKnown(_ thread: ThreadInfo, in header: RoomHeader) -> Bool {
        thread.following != nil || !header.threads || thread.title != L10n.room_panel_thread
    }
}

extension TimelineSnapshot {
    /// Its rows, and before them the parent of its thread, which the core gives apart.
    var messages: [MessageRow] { (thread?.parent).map { [$0] + rows } ?? rows }

    /// Of a message that is drawn.
    func row(_ id: String) -> MessageRow? {
        rows.first { $0.id == id } ?? (thread?.parent).flatMap { $0.id == id ? $0 : nil }
    }

    /// The thread's first message, which has not come.
    func isMissingParent(_ id: String) -> Bool { thread.map { $0.tmid == id && $0.parent == nil } ?? false }
}
