import RustketCore

/// A page about the encryption keys of a workspace.
public enum KeysPage: Equatable, Sendable, Unprinted {
    /// The person enters their encryption password.
    case unlock(server: String)

    var server: String {
        switch self {
        case .unlock(let server): server
        }
    }
}

/// The page for the encryption password. There is one for the whole app, whatever it was opened from.
extension AppModel {
    /// The model of the page that is open.
    public var unlocking: UnlockModel? {
        guard case .unlock(let id)? = keysPage else { return nil }
        return account(id)?.encryption.page
    }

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
    private func open(of account: AccountModel) -> Bool {
        guard account.encryption.open() != nil else { return false }
        endWays()
        account.rooms.letGo()
        keysPage = .unlock(server: account.id)
        return true
    }

    /// The person has put it off, or something else has taken it away. `number`: only this page.
    public func closeKeys(_ number: Int? = nil) {
        guard keysPage != nil, number == nil || unlocking == nil || unlocking?.number == number else { return }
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
        if keysPage?.server == id, unlocking == nil { keysPage = nil }
        guard navigator.path?.server == id else { return }
        openRooms.keysChanged()
    }
}
