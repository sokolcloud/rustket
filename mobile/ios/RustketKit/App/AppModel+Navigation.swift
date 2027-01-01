import RustketCore

/// Which workspace is on screen, and what is open over its rooms.
extension AppModel {
    /// The person's choice: shows an account that exists and is done with "add server".
    public func select(_ id: String) {
        let wasAdding = navigator.addServer
        guard turn(to: id) else { return }
        if wasAdding { addServer.clear() }
    }

    /// Shows an account that exists, also when something else than the person leads there: an address that is half
    /// typed in "add server" waits for them. False: it cannot be shown.
    @discardableResult
    func turn(to id: String) -> Bool {
        guard !closed, !terms.state.pending, accounts.contains(where: { $0.id == id }) else { return false }
        if navigator.addServer { addServer.leaves() }
        waiting = nil
        closeKeys()
        dropRequest { $0 != id }
        for account in accounts where account.id != id { account.rooms.closeSearch() }
        navigator = Navigator(selected: id)
        leave.screenChanged()
        return true
    }

    public func openAddServer() {
        guard !closed, !terms.state.pending, !navigator.addServer else { return }
        addServer.opens()
        waiting = nil
        closeKeys()
        dropRequest()
        navigator = Navigator(selected: navigator.selected, addServer: true)
        leave.screenChanged()
    }

    /// What is open over the shown workspace's rooms.
    public var places: [HomePlace] { ScreenRules.places(navigator, shown: selectedAccount?.id) }

    /// The model of a room or a thread among `places`, made when it came there. Nil once it has left: a page that is
    /// still sliding away keeps the one it began with, which shows its last messages.
    public func room(_ chat: Chat) -> RoomModel? { openRooms.model(chat) }

    /// The model of a room or a thread that came among `places`.
    func opened(_ chat: Chat) -> RoomModel? {
        guard !closed, let id = navigator.path?.server else { return nil }
        return account(id)?.room(
            chat, by: openRooms.opener(of: chat), opened: openRooms.takeEarly(chat),
            isInFront: { [weak self] in self?.chatInFront == chat },
            goesOn: { [weak self] in self?.goesOn(at: .chat(chat), of: id) },
            elsewhere: { [weak self] in self?.goes(to: $0, from: chat, of: id) },
            onGone: { [weak self] in self?.leaveGoneRoom(chat.rid, of: id, hasEnded: true) },
            onThreadGone: { [weak self] in self?.leaveGoneThread(chat, of: id, saying: $0) })
    }

    /// The model of the list of a room's threads among `places`: as `room`.
    public func threads(of rid: String) -> ThreadListModel? { openRooms.threads(of: rid) }

    /// The model of a list of threads that came among `places`, over its room.
    func openedThreads(of rid: String) -> ThreadListModel? {
        guard !closed, let id = navigator.path?.server else { return nil }
        return account(id)?.threads(
            of: rid, over: openRooms.model(Chat(rid: rid)),
            goesOn: { [weak self] in self?.goesOn(at: .threads(rid: rid), of: id) },
            onEnd: { [weak self] in self?.leaveThreads(of: rid, in: id) })
    }

    /// The model of a room that is not among `places` any more.
    func letGo(_ server: String, _ room: RoomModel) {
        guard let account = account(server) else { return room.close() }
        account.leave(room)
    }

    /// The room or the thread that is before the person's eyes as far as the app knows; nil: none. A sheet of a view is
    /// the list's to know.
    var chatInFront: Chat? {
        guard !closed, case .home = screen else { return nil }
        return FrontRules.chat(
            places, isActive: openRooms.isActive,
            isCovered: browser.isUp || leave.ask != nil || warning != nil || keysPage != nil)
    }

    /// A page, a sheet or a question of the room on top lies over the app, also one of the system's for choosing files,
    /// or the page for the encryption password, wherever it was opened.
    public var isRoomCovered: Bool {
        if keysPage != nil { return true }
        guard case .chat(let chat)? = places.last else { return false }
        return openRooms.model(chat).map { $0.isCovered || $0.isUnderSystem } == true || people?.over != nil
    }

    /// Whether the workspace's rooms are on top with nothing over them: a tap that comes late does nothing.
    public func showsRooms(of id: String) -> Bool {
        !closed && screen == .home(id: id) && places.isEmpty && !browser.isUp && leave.ask == nil && warning == nil
            && keysPage == nil
    }

    /// From the rooms of the shown workspace, while they are in front; a room only when it is in the list.
    public func open(_ place: HomePlace) {
        guard place != .notices, case .home(let id) = screen, showsRooms(of: id), let rooms = account(id)?.rooms
        else { return }
        var row: RoomRow?
        var places = [place]
        if case .chat(let chat) = place {
            row = rooms.row(chat.rid)
            guard row != nil else { return }
            places = PathRules.reaching(chat, from: [])
        }
        dropRequest()
        navigator.path = HomePath(server: id, places: places)
        rooms.open(row)
        rooms.letGo()
    }

    /// From "My account", while it is in front.
    public func openNotices() {
        guard !closed, case .home(let id) = screen, !browser.isUp, leave.ask == nil, warning == nil,
            keysPage == nil, let next = PathRules.noticing(from: places)
        else { return }
        dropRequest()
        navigator.path = HomePath(server: id, places: next)
    }

    /// What the back swipe leaves of the places. Anything else that a stack writes is out of date.
    public func setPath(_ places: [HomePlace], for server: String) {
        guard !closed, let path = navigator.path, path.server == server, path.places != places,
            path.places.starts(with: places)
        else { return }
        dropRequest()
        navigator.path = places.isEmpty ? nil : HomePath(server: server, places: places)
    }

    /// Whoever was signed in no longer is, or the workspace is gone.
    func left(_ id: String) {
        if keysPage?.server == id { closeKeys() }
        if navigator.path?.server == id { navigator.path = nil }
        dropRequest { $0 == id }
        for pictures in pictures { pictures.drop(id) }
    }

    /// The list has come without a room that is open.
    func closeGoneRoom(of id: String) {
        guard let path = navigator.path, path.server == id, let rooms = account(id)?.rooms else { return }
        for case .chat(let chat) in path.places {
            switch rooms.place(chat.rid) {
            case .waiting: break
            case .shown: openRooms.listHas(chat.rid)
            case .gone: if !openRooms.isUnlisted(chat.rid) { leaveGoneRoom(chat.rid, of: id, hasEnded: false) }
            }
        }
    }

    /// The person left the room elsewhere, or it was deleted. The list and the room itself both tell it, in
    /// either order: with the place gone the second says nothing, nor does one of its threads, which goes with it.
    /// `hasEnded`: the room itself, else it may only be hidden.
    func leaveGoneRoom(_ rid: String, of id: String, hasEnded: Bool) {
        guard !closed, let path = navigator.path, path.server == id else { return }
        let gone = path.chats(of: rid)
        guard !gone.isEmpty else { return }
        let name = gone.lazy.compactMap { self.openRooms.model($0)?.writing.headerNow()?.name }.first
        let places = path.places.filter {
            switch $0 {
            case .chat(let chat): chat.rid != rid
            case .threads(let other): other != rid
            case .account, .notices: true
            }
        }
        navigator.path = places.isEmpty ? nil : HomePath(server: id, places: places)
        messages.post(account(id)?.saysGone(rid, name, hasEnded: hasEnded) ?? L10n.mobile_room_closed_gone)
    }

    /// The thread alone is not there any more, or could not be opened: its page goes, and whatever was opened from it
    /// stays. `sentence`: why; nil: there is nothing to be said.
    func leaveGoneThread(_ chat: Chat, of id: String, saying sentence: LocalizedText?) {
        guard !closed, let path = navigator.path, path.server == id, path.places.contains(.chat(chat)) else { return }
        let places = path.places.filter { $0 != .chat(chat) }
        navigator.path = places.isEmpty ? nil : HomePath(server: id, places: places)
        if let sentence { messages.post(sentence) }
    }

    /// The list of the room's threads has ended by itself. Whatever was opened from it stays, over the room; what there
    /// is to be said the room says.
    private func leaveThreads(of rid: String, in id: String) {
        guard !closed, let path = navigator.path, path.server == id else { return }
        let places = path.places.filter { $0 != .threads(rid: rid) }
        if places != path.places { navigator.path = HomePath(server: id, places: places) }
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
