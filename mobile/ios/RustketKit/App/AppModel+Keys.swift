import RustketCore

/// A page about the encryption keys of a workspace.
public enum KeysPage: Equatable, Sendable, Unprinted {
    /// The person enters their encryption password.
    case unlock(server: String)
    /// The person is shown the one that this phone made.
    case save(server: String)

    var server: String {
        switch self {
        case .unlock(let server), .save(let server): server
        }
    }
}

/// The pages for the encryption password. There is one for the whole app, whatever it was opened from.
extension AppModel {
    /// The model of the page that is open.
    public var unlocking: UnlockModel? {
        guard case .unlock(let id)? = keysPage else { return nil }
        return account(id)?.encryption.page
    }

    public var saving: SaveModel? {
        guard case .save(let id)? = keysPage else { return nil }
        return account(id)?.encryption.saving
    }

    /// Of the one that is open; nil: none is.
    public var keysNumber: Int? { unlocking?.number ?? saving?.number }

    /// From the rooms of this workspace and from "My account", while they are in front.
    public func openKeys(of id: String) {
        guard !closed, screen == .home(id: id), !browser.isUp, leave.ask == nil, warning == nil, keysPage == nil,
            places.isEmpty || places.last == .account, let account = account(id)
        else { return }
        open(of: account)
    }

    /// From a room that is encrypted, or was. Not while something lies over its messages: whatever that is has its own
    /// page, and two cannot stand over one.
    public func openKeys(in room: RoomModel) {
        guard let account = account(over: room), !browser.isUp, leave.ask == nil, warning == nil, !isRoomCovered,
            room.phase == .open
        else { return }
        // A file that is still loading does not come over it.
        if open(of: account) { room.files.goesOn() }
    }

    @discardableResult
    private func open(of account: AccountModel, atRest: Bool = false) -> Bool {
        let keys = account.encryption
        let next: KeysPage
        switch keys.opens {
        case .unlock where keys.open() != nil: next = .unlock(server: account.id)
        case .save where keys.openSaving(atRest: atRest) != nil: next = .save(server: account.id)
        default: return false
        }
        endWays()
        account.rooms.letGo()
        keysPage = next
        return true
    }

    /// From the question before a sign-out or a removal, which has gone for it. Whoever waits goes on when there is
    /// nothing to be shown any more; the page lets go of it, as each page does that the person opens.
    func showPassword(of id: String) {
        guard !closed, screen == .home(id: id), !browser.isUp, leave.ask == nil, warning == nil, keysPage == nil,
            let account = account(id), account.encryption.opens == .save, open(of: account, atRest: true)
        else { return followRequest() }
    }

    /// What the question before leaving can say of a password that goes.
    func passwordLeft(in id: String) -> LeavePassword {
        guard let account = account(id) else { return .unsure }
        if case .signedOut = account.state.phase { return .signedOut }
        guard screen == .home(id: id) else { return .unsure }
        if account.encryption.canShow { return .shown }
        return account.encryption.isResting ? .loading : .unsure
    }

    /// The person has put it off, or something else has taken it away. `number`: only this page.
    public func closeKeys(_ number: Int? = nil) {
        guard keysPage != nil, number == nil || keysNumber == nil || keysNumber == number else { return }
        keysPage = nil
    }

    func keysPageChanged(from old: KeysPage?) {
        guard old != keysPage, let old else { return }
        account(old.server)?.encryption.closePage()
    }

    /// The account's screen may have gone from under the page.
    func keysScreenChanged() {
        if let keysPage, screen != .home(id: keysPage.server) { closeKeys() }
    }

    /// The keys of a workspace stand otherwise: its rooms are drawn by them, and the page may have done its work.
    func keysChanged(of id: String) {
        if keysPage?.server == id, keysNumber == nil { keysPage = nil }
        guard navigator.path?.server == id else { return }
        openRooms.keysChanged()
    }
}
