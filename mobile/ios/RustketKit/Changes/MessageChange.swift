import RustketCore

/// Something the person changes of a message on the server.
public enum MessageChange: Equatable, Sendable, Unprinted {
    /// `key`: of one of the message's reactions, or an emoji. `emoji`: what it shows; nil for one of the server's own.
    case react(key: String, emoji: String?, on: Bool)
    case pin(Bool)
    case star(Bool)
    case delete
    case markUnread
    /// `base`: the text that it takes the place of; nil: whatever is there. Only `MessageEdit` asks for it.
    case edit(String, base: String?)
    /// Of the thread that the message begins or is in. `RoomModel.follow` asks for it, by the thread.
    case follow(Bool)

    public enum Kind: Hashable, CaseIterable, Sendable { case react, pin, star, delete, markUnread, edit, follow }

    public var kind: Kind {
        switch self {
        case .react: return .react
        case .pin: return .pin
        case .star: return .star
        case .delete: return .delete
        case .markUnread: return .markUnread
        case .edit: return .edit
        case .follow: return .follow
        }
    }

    /// As the menu calls it.
    var name: LocalizedText {
        switch self {
        case .react(_, _, let on): return on ? L10n.room_timeline_act_react : L10n.mobile_room_remove_reaction
        case .pin(let on): return on ? L10n.room_timeline_act_pin : L10n.room_timeline_act_unpin
        case .star(let on): return on ? L10n.room_timeline_act_star : L10n.room_timeline_act_unstar
        case .delete: return L10n.room_timeline_act_delete
        case .markUnread: return L10n.room_timeline_act_mark_unread
        case .edit: return L10n.room_timeline_act_edit
        case .follow(let on): return on ? L10n.room_timeline_act_follow : L10n.room_timeline_act_unfollow
        }
    }

    /// Both are of one kind, and of one reaction: a chip has a key of the server, the quick row an emoji.
    func isSame(as other: MessageChange) -> Bool {
        guard case .react(let key, let emoji, _) = self, case .react(let otherKey, let otherEmoji, _) = other else {
            return kind == other.kind
        }
        if key == otherKey { return true }
        guard let emoji, let otherEmoji else { return false }
        return QuickRules.bare(emoji) == QuickRules.bare(otherEmoji)
    }

    func ask(_ room: any RoomCalls, _ message: String) async throws {
        switch self {
        case .react(let key, _, let on): try await room.react(message, reaction: key, on: on)
        case .pin(let on): try await room.pinMessage(message, pin: on)
        case .star(let on): try await room.starMessage(message, star: on)
        case .delete: try await room.deleteMessage(message)
        case .markUnread: try await room.markUnread(message)
        case .edit(let text, let base):
            // Stricter than the core, as `ComposerLine` is.
            if ComposerLine.refusesPlainText(room.snapshot().header) { throw FfiError.EncryptionRequired }
            try await room.edit(message, text: text, base: base)
        case .follow(let on): try await room.followThread(message, follow: on)
        }
    }
}

/// How a change has ended.
struct ChangeTold: Sendable, Unprinted {
    enum End: Equatable, Sendable, Unprinted {
        case done
        /// `isCertain`: nothing was changed. Else nobody knows it.
        case failed(isCertain: Bool, LocalizedText)
    }

    /// Where it was asked for.
    let chat: Chat
    /// The room's name when it was asked for.
    let room: String
    let message: String
    let change: MessageChange
    let end: End
    /// It was asked for in the list of the room's threads.
    var isOfList = false
}

/// A change that is done, once for each number.
public struct ChangeDone: Equatable, Sendable, Unprinted {
    public let number: Int
    public let rid: String
    /// Whose row it was.
    public let message: String
    public let change: MessageChange

    /// What is said by ear.
    public var said: LocalizedText {
        // "Edit" alone would sound like its beginning.
        if change.kind == .edit { return L10n.account_saved }
        guard case .react(let key, let emoji, let on) = change else { return change.name }
        let shown = emoji ?? key
        return on ? L10n.mobile_room_quick_reaction(emoji: shown) : L10n.mobile_room_quick_reaction_given(emoji: shown)
    }
}

/// The sentences for what was not changed, or not for sure.
enum ChangeFailure {
    /// The core's word; of what is no error of the core nobody knows it.
    static func mayHaveHappened(_ error: any Error) -> Bool { (error as? FfiError)?.mayHaveHappened() ?? true }

    /// Why something was refused. `send`: the header's now, which can know it better.
    static func why(_ error: any Error, send: SendAvailability?) -> LocalizedText {
        switch (error as? FfiError)?.info().kind {
        // One can write there: it is the change that is not possible.
        case .encryptionRequired where send == .allowed: return L10n.mobile_refusal_encrypted
        case .refused(.roomNotWritable), .encryptionRequired: return SendFailure.text(error, send: send)
        case .unknownRoom: return L10n.mobile_room_closed_gone
        default: return Sentences.inRoom(error)
        }
    }

    static func text(_ action: LocalizedText, _ why: LocalizedText) -> LocalizedText {
        L10n.mobile_report_failed_why(failed: action, why: why)
    }

    /// `isNotLoaded`: the message has no row, and is not known to be deleted.
    static func text(
        _ change: MessageChange, _ error: any Error, send: SendAvailability?, isNotLoaded: Bool = false
    ) -> LocalizedText {
        let isOpen = mayHaveHappened(error)
        // The page is gone with the choice: it has sentences of its own.
        if change == .markUnread { return isOpen ? L10n.mobile_action_maybe_unread : L10n.app_mark_unread_failed }
        if isNotLoaded, isGone(error) { return L10n.room_timeline_action_failed(action: change.name) }
        // Whether it was to be followed or not: the bell shows which of the two it is.
        let name = change.kind == .follow ? L10n.room_panel_thread_follow_failed : change.name
        return text(name, isOpen ? L10n.mobile_action_maybe_done : why(error, send: send))
    }

    /// The core has no row of the message. Whether it was deleted the timeline knows.
    static func isGone(_ error: any Error) -> Bool {
        (error as? FfiError)?.info().kind == .refused(refusal: .messageGone)
    }

    /// The account ends or nobody is signed in: that is said elsewhere, or is what the person wanted.
    static func isEnd(_ error: any Error) -> Bool {
        switch (error as? FfiError)?.info().kind {
        case .notSignedIn, .accountStopped, .cancelled: return true
        default: return false
        }
    }
}
