import RustketCore

/// The number on the icon: the unread messages of all workspaces. The iPhone's alone.
enum BadgeRules {
    struct Account: Equatable, Sendable {
        let phase: AccountPhase
        /// Its number, if there is one.
        let unread: Unread
    }

    enum Unread: Equatable, Sendable {
        /// Of a list that has what the server has.
        case known(UInt64)
        /// The server does not answer: its last list counts, nil: there was none.
        case last(UInt64?)
        /// It may still answer.
        case awaited
    }

    static let most = 9_999

    /// Nil: the icon keeps what it shows, which the last notification may have brought.
    static func value(accounts: [Account], isOn: Bool, isAllowed: Bool) -> Int? {
        guard isAllowed else { return nil }
        guard isOn else { return 0 }
        if accounts.contains(where: { $0.phase == .restoring || $0.phase == .waitingForSecrets }) { return nil }
        var sum = 0
        for account in accounts where PushRules.isIn(account.phase) {
            switch account.unread {
            case .known(let unread): sum += Int(clamping: min(unread, UInt64(most)))
            case .last(let unread): sum += Int(clamping: min(unread ?? 0, UInt64(most)))
            case .awaited: return nil
            }
        }
        return min(sum, most)
    }

    /// A try to connect has failed. The first one after a loss is told before it is made.
    static func hasFailed(_ connection: Connection) -> Bool {
        switch connection {
        case .offline, .connecting, .online: return false
        case .reconnecting(let attempt, _, let reason): return attempt > 1 || reason != nil
        case .failed: return true
        }
    }
}
