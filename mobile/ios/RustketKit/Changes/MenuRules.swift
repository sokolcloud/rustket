import RustketCore

/// What may be chosen for a message.
public enum MenuEntry: Hashable, CaseIterable, Sendable {
    case replyThread, quote, reactions
    case copyText, selectText, copyLink
    case edit, pin, unpin, star, unstar, markUnread, follow, unfollow
    case report, reportUser
    case delete

    public var name: LocalizedText {
        switch self {
        case .replyThread: return L10n.room_timeline_act_reply_thread
        case .quote: return L10n.room_timeline_act_quote
        case .reactions: return L10n.room_timeline_act_reactions
        case .copyText: return L10n.room_timeline_act_copy_text
        case .selectText: return L10n.mobile_room_select_text
        case .copyLink: return L10n.room_timeline_act_copy_link
        case .edit: return L10n.room_timeline_act_edit
        case .pin: return L10n.room_timeline_act_pin
        case .unpin: return L10n.room_timeline_act_unpin
        case .star: return L10n.room_timeline_act_star
        case .unstar: return L10n.room_timeline_act_unstar
        case .markUnread: return L10n.room_timeline_act_mark_unread
        case .follow: return L10n.room_timeline_act_follow
        case .unfollow: return L10n.room_timeline_act_unfollow
        case .report: return L10n.room_timeline_act_report
        case .reportUser: return L10n.moderation_act_report_user
        case .delete: return L10n.room_timeline_act_delete
        }
    }

    /// It takes something away for good.
    public var isDestructive: Bool { self == .delete }

    /// A line stands between two groups.
    var group: Int {
        switch self {
        case .replyThread, .quote, .reactions: return 0
        case .copyText, .selectText, .copyLink: return 1
        case .edit, .pin, .unpin, .star, .unstar, .markUnread, .follow, .unfollow: return 2
        case .report, .reportUser, .delete: return 3
        }
    }
}

public struct MessageMenu: Equatable, Sendable, Unprinted {
    /// None of them is empty.
    public let groups: [[MenuEntry]]
    /// The quick reactions above them; empty: the message takes none.
    public let quick: [QuickReaction]
    /// "Share file", or one for each.
    public var files: [FileChoice] = []

    public enum Part: Equatable, Sendable, Unprinted {
        case entries([MenuEntry])
        case files([FileChoice])
    }

    /// Below the quick reactions, with a line between two of them. The files stand before what changes the message.
    public var parts: [Part] {
        let copies = groups.prefix { $0.allSatisfy { $0.group <= MenuEntry.copyText.group } }
        return copies.map(Part.entries) + (files.isEmpty ? [] : [.files(files)])
            + groups.dropFirst(copies.count).map(Part.entries)
    }

    public var isEmpty: Bool { groups.isEmpty && quick.isEmpty && files.isEmpty }
}

/// The menu of a message, in the order that Android has (`mobile/rules/message-actions.json`). "Share file" is only
/// here: Android has it at the file itself.
public enum MenuRules {
    /// Whether the core may list anything for the message: it is the server's, and it is no line of the system and none
    /// that stands for a removed one.
    static func mayAct(_ row: MessageRow) -> Bool {
        guard row.delivery == .sent, !row.ephemeral else { return false }
        switch row.body {
        case .rich, .encrypted: return true
        case .system, .removed: return false
        }
    }

    /// `actions`: the core's, in its order; `own`: what the row offers by itself, which is all there is before they
    /// come. `reactions`: what the message has. `line`: what stands at the room's end: only a field takes an edit.
    /// `isInThread`: the page is the thread that a reply would go to.
    static func menu(
        _ actions: [MessageAction], own: RowChoices, reactions: [ReactionStub] = [], line: ComposerLine = .unknown,
        isInThread: Bool = false
    ) -> MessageMenu {
        var entries = actions.compactMap(entry)
        if line != .field { entries.removeAll { $0 == .edit } }
        if isInThread { entries.removeAll { $0 == .replyThread } }
        // Whether the row can be quoted here it knows itself: the core knows nothing of a covered text.
        if !own.quote { entries.removeAll { $0 == .quote } }
        if own.quote, !entries.contains(.quote) { entries.insert(.quote, at: entries.first == .replyThread ? 1 : 0) }
        if own.copy {
            let place = entries.firstIndex { $0.group >= MenuEntry.copyText.group } ?? entries.endIndex
            entries.insert(contentsOf: [.copyText, .selectText], at: place)
        }
        var groups: [[MenuEntry]] = []
        for entry in entries {
            if groups.last?.last?.group == entry.group {
                groups[groups.count - 1].append(entry)
            } else {
                groups.append([entry])
            }
        }
        return MessageMenu(
            groups: groups, quick: actions.contains(.react) ? QuickRules.row(reactions) : [], files: own.files)
    }

    /// Nil: it is no entry, or nothing here can do it yet.
    private static func entry(_ action: MessageAction) -> MenuEntry? {
        switch action {
        case .quote: return .quote
        case .reactions: return .reactions
        case .copyLink: return .copyLink
        case .edit: return .edit
        case .pin: return .pin
        case .unpin: return .unpin
        case .star: return .star
        case .unstar: return .unstar
        case .markUnread: return .markUnread
        case .report: return .report
        case .reportUser: return .reportUser
        case .delete: return .delete
        case .replyInThread: return .replyThread
        case .follow: return .follow
        case .unfollow: return .unfollow
        // The quick reactions.
        case .react: return nil
        case .forward, .startDiscussion: return nil
        }
    }
}
