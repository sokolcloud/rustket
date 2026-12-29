import RustketCore

/// What the rules of notifications ask of an account. A copy: it holds neither the model nor the core.
struct PushAccount: Sendable, Unprinted {
    let id: String
    let url: String
    let phase: AccountPhase
    /// The id of whoever is signed in; nil: it is not known, or nobody is.
    let user: String?
    let connection: Connection
    /// Of the state, which the phase and the connection are from.
    let revision: UInt64
    let list: List

    /// Of the newest list of the rooms, whatever is searched for.
    struct List: Sendable, Unprinted {
        let revision: UInt64
        let isLoaded: Bool
        let isCaughtUp: Bool
        let unread: UInt64
        /// By the rooms' ids (`ReadElsewhere`).
        let readUpTo: [String: Int64]
    }
}

extension PushAccount {
    @MainActor
    init(_ account: AccountModel) {
        let (state, list) = (account.state, account.rooms.latest)
        self.init(
            id: account.id, url: account.info.url, phase: state.phase, user: state.me?.userId,
            connection: state.connection, revision: state.revision,
            list: List(
                revision: list.revision, isLoaded: list.loaded, isCaughtUp: list.caughtUp, unread: list.unreadTotal,
                readUpTo: account.rooms.readUpTo))
    }
}
