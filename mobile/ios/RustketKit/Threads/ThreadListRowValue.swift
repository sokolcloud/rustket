import RustketCore

/// Who follows a thread: some faces, and how many more there are.
public struct ThreadFollowers: Equatable, Sendable, Unprinted {
    public struct Face: Equatable, Sendable, Unprinted {
        /// The core gives no name with it: until the picture is there only the ground stands there.
        public let avatarUrl: String
        public let ground: UInt32
    }

    static let most = 2

    public let faces: [Face]
    /// "+3", after the faces. Nil: they are all.
    public let more: String?
    /// "5 followers": drawn where there is no face, and always heard.
    public let count: String

    /// Nil: nobody follows it.
    init?(_ row: ThreadListRow, texts: Texts) {
        let faces = row.followers.prefix(Self.most)
        let total = max(row.followerCount, UInt64(faces.count))
        guard total > 0 else { return nil }
        self.faces = faces.map { Face(avatarUrl: $0.avatarUrl, ground: AvatarRules.ground($0.userId)) }
        let others = total - UInt64(faces.count)
        more = faces.isEmpty || others == 0 ? nil : "+\(others)"
        count = texts.resolve(L10n.room_panel_followers(count: Int64(clamping: total)))
    }
}

/// Something VoiceOver offers on a row of the list of threads.
public struct ThreadListAction: Equatable, Sendable, Unprinted {
    public enum Kind: Equatable, Sendable {
        /// `AppModel.openThread(_:from:)`, as a tap on the row.
        case open
        /// `ThreadListModel.ring`.
        case ring(MenuEntry)
    }

    public let name: String
    public let kind: Kind
}

/// A thread as a row of the list shows it, ready to be drawn; no facade type in it.
public struct ThreadListRowValue: Equatable, Sendable, Identifiable, Unprinted {
    /// The thread's.
    public let id: String
    /// Who began it. Nil with all but `waits` and `mark`: only the store knows of the thread.
    public let author: RowAuthor?
    /// When it was begun.
    public let time: String?
    /// Its first message on one line.
    public let preview: String?
    public let replies: String?
    public let lastReply: String?
    public let followers: ThreadFollowers?
    public let unread: ThreadDot?
    /// "Not sent: …", with the text that waits there.
    public let waits: String?
    /// The one mark of what the person typed there.
    public let mark: RowMark?
    /// The whole row, which is one element.
    public let spoken: String
    public let actions: [ThreadListAction]
    let following: FollowState?

    /// One of `row` and `waiting` is there.
    init(_ id: String, _ row: ThreadListRow?, waiting: WaitingText?, in context: RowContext) {
        let texts = context.texts
        self.id = id
        author = row.map { RowAuthor($0.author) }
        time = row.flatMap { context.recent($0.tsMs) }
        preview = row.map { texts.resolve($0.preview.text) }
        replies = row.map { texts.resolve(L10n.room_panel_replies(count: String($0.replies))) }
        lastReply = row?.lastReplyMs.flatMap(context.recent).map { texts.resolve(L10n.room_panel_last_reply(time: $0)) }
        followers = row.flatMap { ThreadFollowers($0, texts: texts) }
        unread = row?.unread.map { ThreadDot($0, texts: texts) }
        waits = waiting.map { texts.resolve(L10n.mobile_thread_unsent(text: $0.line)) }
        mark = RowRules.typedMark(row?.unsent ?? (waiting?.isFailed == true ? .failed : nil), hasDraft: waiting != nil)
        following = row?.following

        let bell = ThreadRules.bell(following, isBusy: false)
        // "Not sent: …" says as much as the marks of a draft and of a failure.
        let marked = waits != nil && mark != .waiting ? nil : mark.map { texts.resolve(RowRules.markText($0)) }
        spoken = RowRules.joined(
            [
                author?.name, time, preview, marked, waits, replies, lastReply, followers?.count, unread?.words,
                bell?.label.map(texts.resolve),
            ].compactMap { $0 })
        actions =
            [ThreadListAction(name: replies ?? waits ?? "", kind: .open)]
            + (bell?.offers ?? []).map { ThreadListAction(name: texts.resolve($0.name), kind: .ring($0)) }
    }
}
