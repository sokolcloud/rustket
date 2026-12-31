import RustketCore

/// What names a thread to the core, and the thread.
struct ThreadOpening: Equatable, Sendable, Unprinted {
    /// A message of the thread that the server has. The list goes to it when it is a reply.
    let message: String
    let thread: String
}

/// The bell of a thread's page.
public struct ThreadBell: Equatable, Sendable, Unprinted {
    /// Whether the person follows the thread; nil: not known.
    public let label: LocalizedText?
    /// A call for it is under way: it takes no tap.
    public let isBusy: Bool
    /// One: a tap asks for it. Two: a tap opens a menu of them.
    public let offers: [MenuEntry]
}

/// The rules of threads, as Android has them (`mobile/rules/threads.json`).
enum ThreadRules {
    /// A reply that the server does not have yet names its thread by the parent.
    static func opening(_ row: MessageRow) -> ThreadOpening {
        let thread = row.tmid ?? row.id
        return ThreadOpening(message: row.delivery == .sent ? row.id : thread, thread: thread)
    }

    /// Nil: there is none. It shows only what the core says, also while a call is under way.
    static func bell(_ following: FollowState?, isBusy: Bool) -> ThreadBell? {
        switch following {
        case nil: return nil
        case .following?:
            return ThreadBell(label: L10n.room_panel_thread_following, isBusy: isBusy, offers: [.unfollow])
        case .notFollowing?:
            return ThreadBell(label: L10n.room_panel_thread_not_following, isBusy: isBusy, offers: [.follow])
        case .unknown?: return ThreadBell(label: nil, isBusy: isBusy, offers: [.follow, .unfollow])
        }
    }

    /// The words of the box: a direct chat is no channel.
    static func alsoSend(_ kind: RoomKind?) -> LocalizedText {
        switch kind {
        case .direct?, .groupDirect?: L10n.mobile_thread_also_send_direct
        default: L10n.room_panel_thread_also_send
        }
    }

    /// What the page of a thread says that has ended. `isOfRoom`: the room has ended with it, whose page says it, so that
    /// it is said once.
    static func closed(_ reason: RoomClosedReason) -> (sentence: LocalizedText, isOfRoom: Bool) {
        switch reason {
        case .threadGone: return (L10n.mobile_thread_closed_gone, false)
        case .gone: return (L10n.mobile_room_closed_gone, true)
        case .signedOut: return (L10n.mobile_room_closed_signed_out, true)
        }
    }
}

/// "Also send to channel" under the field of a thread. The server's word fills it in once for each message, unless the
/// person has chosen, also while the message before is on its way.
struct AlsoSendBox: Equatable, Sendable {
    private(set) var isOn = false
    private(set) var isChosen = false
    private var isFilledIn = false
    /// Since the last tap on "Send".
    private var isChosenSince = false

    /// `ThreadInfo.alsoSendDefault` of a timeline; nil: not known yet.
    mutating func says(_ value: Bool?) {
        guard let value, !isFilledIn else { return }
        isFilledIn = true
        if !isChosen { isOn = value }
    }

    mutating func set(_ on: Bool) { (isOn, isChosen, isChosenSince) = (on, true, true) }

    /// The tap on "Send": what goes with its message. A choice from now on is for the next one.
    mutating func tap() -> Bool {
        isChosenSince = false
        return isOn
    }

    /// The message of the last tap was sent; `value`: as for `says`, now.
    mutating func sent(_ value: Bool?) {
        guard !isChosenSince else { return }
        (isChosen, isFilledIn) = (false, false)
        says(value)
    }
}
