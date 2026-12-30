import RustketCore

/// What a notification opens. The ids are a server's.
struct PushTarget: Equatable, Sendable, Unprinted {
    let account: String
    let room: String?
    let thread: String?
}

/// The rules of notifications, as Android has them (`mobile/rules/push.json`).
enum PushRules {
    /// Whether the phone's address for notifications is wanted. Nil: only the accounts can say, and none is known to
    /// be signed in while one still may be.
    static func wanted(isOn: Bool, isAllowed: Bool, phases: [AccountPhase]) -> Bool? {
        guard isOn, isAllowed else { return false }
        if phases.contains(where: isIn) { return true }
        return phases.contains { $0 == .restoring || $0 == .waitingForSecrets } ? nil : false
    }

    static func isIn(_ phase: AccountPhase) -> Bool { phase == .signedIn || phase == .suspended }

    /// Whether the system's question may be put. `hasAsked`: this process has put it already.
    static func asks(isOn: Bool, permission: PushPermission, hasAsked: Bool, termsAccepted: Bool) -> Bool {
        isOn && permission == .never && !hasAsked && termsAccepted
    }

    /// In the foreground the rooms themselves show what is new. In the background the system asks nobody.
    static func shows(kind: PushNoteKind, inForeground: Bool, isOn: Bool) -> Bool {
        isOn && (!inForeground || kind == .plain)
    }

    /// Nil: nothing but the app itself. The ids come from outside: whoever holds the phone's address can write one.
    static func target(account: String?, room: String?, thread: String?, accounts: [String]) -> PushTarget? {
        guard let account = id(account), accounts.contains(account) else { return nil }
        let room = id(room)
        return PushTarget(account: account, room: room, thread: room == nil ? nil : id(thread))
    }

    /// Whether a server may have the phone's address after a sign-out that it did not confirm; `status`: before it.
    static func mayBeHeld(_ status: PushStatus) -> Bool {
        switch status {
        case .registered, .waiting, .failed: return true
        case .noToken, .serverOff, .officialGateway: return false
        }
    }

    // What goes from the Notification Center

    /// Whether the person has read it: it is of the room before their eyes, or of a thread there; before a thread only
    /// what is of that one.
    static func isSeen(_ note: PushNote, in room: SeenRoom) -> Bool {
        note.accountId == room.server && note.roomId == room.chat.rid
            && (room.chat.thread == nil || note.threadId == room.chat.thread)
    }

    /// Whether a notification in which the core reads nothing belongs to nobody here. That it reads nothing proves
    /// nothing by itself: a workspace may have been added under another address than its server names. `isKept`: the core
    /// still has its user, or without one anybody, though the app shows them as signed out.
    static func isNobodys(_ origin: PushOrigin, accounts: [PushAccount], isKept: Bool) -> Bool {
        guard origin.isOfRoom, !isKept else { return false }
        guard let user = origin.user else {
            return accounts.allSatisfy { isSignedOut($0) }
        }
        return accounts.allSatisfy { $0.user != user && !isUndecided($0) }
    }

    /// Nobody has signed out there, and it is not known who it is.
    private static func isUndecided(_ account: PushAccount) -> Bool { !isSignedOut(account) && account.user == nil }

    static func isSignedOut(_ account: PushAccount) -> Bool {
        if case .signedOut = account.phase { true } else { false }
    }

    /// The core's longest id, in bytes of UTF-8.
    private static let longestId = 255

    private static func id(_ value: String?) -> String? {
        guard let value, !value.isEmpty, value.utf8.count <= longestId,
            !value.unicodeScalars.contains(where: { $0.properties.generalCategory == .control })
        else { return nil }
        return value
    }

    /// The system lets the app show nothing, and the person wants it to.
    static func blocked(isOn: Bool, permission: PushPermission) -> LocalizedText? {
        isOn && permission == .denied ? L10n.mobile_push_blocked : nil
    }

    /// What an account's state means, one sentence under the other. `hasFailed`: the system gave no address.
    static func lines(of push: PushState, hasFailed: Bool) -> [LocalizedText] {
        let state =
            switch push.status {
            case .registered: L10n.mobile_push_state_registered
            case .waiting: L10n.mobile_push_state_waiting
            case .failed: L10n.mobile_push_state_failed
            case .serverOff: L10n.mobile_push_state_server_off
            case .officialGateway: L10n.mobile_push_official_gateway
            case .noToken: hasFailed ? L10n.mobile_push_no_address : L10n.mobile_push_state_no_token
            }
        // The state's own sentence says it already.
        let hasNote = push.officialGateway == true && push.status != .officialGateway
        return hasNote ? [state, L10n.mobile_push_official_gateway] : [state]
    }
}
