import RustketCore

/// The room's button for its threads, with the mark of the room list.
public struct ThreadsButton: Equatable, Sendable {
    public let badge: Badge?
    /// Only without a badge.
    public let dot: BadgeTone?
    /// Threads of the room are unread, with or without a mark for them.
    let isUnread: Bool
    /// A text of the person's waits in one of them: the mark of a draft.
    public let mark: RowMark?

    /// The filter with which the list begins.
    var opens: ThreadFilter { isUnread ? .unread : .all }

    public func spoken(_ texts: Texts) -> Spoken {
        let kind = (badge?.tone ?? dot).flatMap(RowRules.badgeKindText)
        // A number says that something is unread, and so does the kind.
        let unread = isUnread && badge == nil && kind == nil ? L10n.mobile_room_mark_unread : nil
        let value = [badge.map(RowRules.badgeText), kind, unread, mark.map(RowRules.markText)]
        return Spoken(
            label: texts.resolve(L10n.room_header_threads),
            value: RowRules.joined(value.compactMap { $0 }.map(texts.resolve)))
    }
}

/// What stands after the rows of a list of threads, or alone in their place.
public enum ThreadListFooter: Equatable, Sendable, Unprinted {
    case none
    case loading
    /// A page did not come: `L10n.mobile_thread_list_failed`, below it why, and "Retry".
    case error(why: LocalizedText)
    /// `L10n.room_panel_no_threads`.
    case empty
    /// The list could not be opened: as `error`.
    case failed(why: LocalizedText)

    public var isFailure: Bool {
        switch self {
        case .error, .failed: return true
        case .none, .loading, .empty: return false
        }
    }
}

/// A list of threads as it stands.
struct ThreadListState: Unprinted {
    /// Nil until the first snapshot.
    var list: ThreadListSnapshot?
    /// Why it could not be opened.
    var failed: LocalizedText?
    /// A page was asked for and has not come.
    var isPaging = false
    /// Why the last page did not come, where the snapshot does not say so.
    var pageFailed: LocalizedText?

    fileprivate var error: LocalizedText? { list?.error.map { Sentences.inRoom($0) } ?? pageFailed }
}

/// What a list of threads was asked for.
struct ThreadListQuery: Equatable, Sendable, Unprinted {
    var filter: ThreadFilter
    /// Without the white space at their ends.
    var words = ""
}

/// The rules of the list of a room's threads, as Android has them (`mobile/rules/threads.json`).
public enum ThreadListRules {
    /// In the order in which they stand.
    public static let filters: [ThreadFilter] = [.all, .following, .unread]

    public static func name(_ filter: ThreadFilter) -> LocalizedText {
        switch filter {
        case .all: return L10n.room_panel_all
        case .following: return L10n.room_panel_following
        case .unread: return L10n.room_panel_unread
        }
    }

    /// The longest words that the core takes, in Unicode scalars.
    static let longest = 1000

    static func cut(_ words: String) -> String {
        let all = words.unicodeScalars
        guard let end = all.index(all.startIndex, offsetBy: longest, limitedBy: all.endIndex), end < all.endIndex
        else { return words }
        return String(all[..<end])
    }

    /// Nil: the room has no threads, or nothing is known of it yet. `hasText`: a text of the person's waits in one.
    static func button(_ header: RoomHeader?, hasText: Bool = false) -> ThreadsButton? {
        guard let header, header.threads else { return nil }
        let badge = header.threadsUnread.flatMap {
            $0.count > 0 ? Badge(count: $0.count, tone: RowRules.tone($0.variant)) : nil
        }
        let dot = header.threadsUnread.flatMap { badge == nil && $0.dot ? RowRules.tone($0.variant) : nil }
        return ThreadsButton(
            badge: badge, dot: dot, isUnread: badge != nil || dot != nil || !header.unreadThreads.isEmpty,
            mark: RowRules.typedMark(nil, hasDraft: hasText))
    }

    /// `shown`: the rows that stand there, also those of threads in which a text waits and that the list does not have.
    static func footer(_ state: ThreadListState, shown: Int = 0) -> ThreadListFooter {
        if let why = state.failed { return .failed(why: why) }
        guard let list = state.list, !list.loading, !state.isPaging else { return .loading }
        if let why = state.error { return .error(why: why) }
        return list.rows.isEmpty && shown == 0 ? .empty : .none
    }

    static func showsRows(_ state: ThreadListState) -> Bool {
        state.failed == nil && state.list?.rows.isEmpty == false
    }

    /// The next page is asked for once the end of the list is in view.
    static func asksMore(_ state: ThreadListState) -> Bool {
        guard state.failed == nil, !state.isPaging, let list = state.list else { return false }
        return list.hasMore && !list.loading && state.error == nil
    }

    /// How the list has ended, to be heard. Nil: it has not, or it has failed, which is heard by itself. `shown`: as in
    /// `footer`; they count where the list has none.
    static func outcome(_ state: ThreadListState, shown: Int = 0) -> LocalizedText? {
        guard let list = state.list, [.none, .empty].contains(footer(state)) else { return nil }
        if list.rows.isEmpty, shown == 0, !list.hasMore { return L10n.room_panel_no_threads }
        let count = list.rows.isEmpty ? shown : list.rows.count
        return L10n.mobile_find_found(count: max(Int64(clamping: list.total), Int64(count)))
    }

    /// Why nobody searches here, in place of the field.
    static func sentence(_ block: SearchBlock) -> LocalizedText {
        switch block {
        case .encrypted: return L10n.e2e_search_encrypted
        case .asks: return L10n.e2e_search_asks
        case .asksHere: return L10n.e2e_search_asks_here
        case .unknown: return L10n.e2e_search_unknown
        }
    }

    /// What is left of the words: they wait only while it is not known yet whether the room is encrypted.
    static func kept(_ words: String, under block: SearchBlock?) -> String {
        block == nil || block == .unknown ? words : ""
    }
}
