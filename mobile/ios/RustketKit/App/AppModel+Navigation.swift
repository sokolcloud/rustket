import RustketCore

/// Which workspace is on screen, and what is open over its rooms.
extension AppModel {
    /// Shows an account that exists and leaves "add server".
    public func select(_ id: String) {
        guard !closed, !terms.state.pending, accounts.contains(where: { $0.id == id }) else { return }
        if navigator.addServer { addServer.clear() }
        waiting = nil
        dropRequest { $0 != id }
        for account in accounts where account.id != id { account.rooms.closeSearch() }
        navigator = Navigator(selected: id)
        leave.screenChanged()
    }

    public func openAddServer() {
        guard !closed, !terms.state.pending, !navigator.addServer else { return }
        addServer.clear()
        waiting = nil
        dropRequest()
        navigator = Navigator(selected: navigator.selected, addServer: true)
        leave.screenChanged()
    }

    /// What is open over the shown workspace's rooms.
    public var places: [HomePlace] { ScreenRules.places(navigator, shown: selectedAccount?.id) }

    /// The model of a room among `places`, made when the room came there. Nil once it has left: a page that is
    /// still sliding away keeps the one it began with, which shows its last messages.
    public func room(_ rid: String) -> RoomModel? { openRooms.model(rid) }

    /// The model of a room that came among `places`.
    func opened(_ rid: String) -> RoomModel? {
        guard !closed, let id = navigator.path?.server else { return nil }
        return account(id)?.room(
            rid, opened: openRooms.takeEarly(rid), isInFront: { [weak self] in self?.roomInFront == rid },
            onGone: { [weak self] in self?.leaveGoneRoom(rid, of: id) })
    }

    /// The model of a room that is not among `places` any more.
    func letGo(_ server: String, _ room: RoomModel) {
        guard let account = account(server) else { return room.close() }
        account.leave(room)
    }

    /// The room that is before the person's eyes as far as the app knows; nil: none. A sheet of a view is the
    /// list's to know.
    var roomInFront: String? {
        guard !closed, case .home = screen else { return nil }
        return FrontRules.room(
            places, isActive: openRooms.isActive, isCovered: browser.isUp || leave.ask != nil || warning != nil)
    }

    /// The page "Select text…" lies over the app.
    public var isSelectingText: Bool {
        guard case .room(let rid)? = places.last else { return false }
        return openRooms.model(rid)?.selecting != nil
    }

    /// Whether the workspace's rooms are on top with nothing over them: a tap that comes late does nothing.
    public func showsRooms(of id: String) -> Bool {
        !closed && screen == .home(id: id) && places.isEmpty && !browser.isUp && leave.ask == nil && warning == nil
    }

    /// From the rooms of the shown workspace, while they are in front; a room only when it is in the list.
    public func open(_ place: HomePlace) {
        guard case .home(let id) = screen, showsRooms(of: id), let rooms = account(id)?.rooms else { return }
        var row: RoomRow?
        if case .room(let rid) = place {
            row = rooms.row(rid)
            guard row != nil else { return }
        }
        dropRequest()
        navigator.path = HomePath(server: id, places: [place])
        rooms.open(row)
        rooms.letGo()
    }

    /// What the back swipe leaves of the places. Anything else that a stack writes is out of date.
    public func setPath(_ places: [HomePlace], for server: String) {
        guard !closed, let path = navigator.path, path.server == server, path.places != places,
            path.places.starts(with: places)
        else { return }
        navigator.path = places.isEmpty ? nil : HomePath(server: server, places: places)
    }

    /// Whoever was signed in no longer is, or the workspace is gone.
    func left(_ id: String) {
        if navigator.path?.server == id { navigator.path = nil }
        dropRequest { $0 == id }
        pictures?.drop(id)
    }

    /// The list has come without a room that is open.
    func closeGoneRoom(of id: String) {
        guard let path = navigator.path, path.server == id, let rooms = account(id)?.rooms else { return }
        for case .room(let rid) in path.places {
            switch rooms.place(rid) {
            case .waiting: break
            case .shown: openRooms.listHas(rid)
            case .gone: if !openRooms.isUnlisted(rid) { leaveGoneRoom(rid, of: id) }
            }
        }
    }

    /// The person left the room elsewhere, or it was deleted. The list and the room itself both tell it, in
    /// either order: with the place gone the second says nothing.
    func leaveGoneRoom(_ rid: String, of id: String) {
        guard !closed, let path = navigator.path, path.server == id, path.places.contains(.room(rid: rid)) else {
            return
        }
        let header = openRooms.model(rid)?.writing.headerNow()
        let places = path.places.filter { $0 != .room(rid: rid) }
        navigator.path = places.isEmpty ? nil : HomePath(server: id, places: places)
        messages.post(account(id)?.saysGone(rid, header) ?? L10n.mobile_room_closed_gone)
    }

    /// False when there is nothing to close.
    @discardableResult
    public func back() -> Bool {
        guard !closed, let next = ScreenRules.back(navigator, from: screen) else { return false }
        navigator = next
        waiting = nil
        addServer.clear()
        leave.screenChanged()
        return true
    }
}
