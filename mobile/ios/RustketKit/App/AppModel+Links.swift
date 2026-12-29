import RustketCore

/// The ways to a room and to a message in it: by a link or a quote in a message, and by a link from outside.
extension AppModel {
    /// A room is opened, waited for or a message looked for, for the page that is on top. Over the rooms a wait does not
    /// show.
    public var isOnTheWay: Bool {
        if roomRequest?.isUnderPage == true, !places.isEmpty { return true }
        guard case .chat(let chat)? = places.last else { return way.isOpening }
        return way.isOpening || openRooms.model(chat)?.reading.isSeeking == true
    }

    /// Another one for each link, quote and notification that is followed, whatever it takes to get there.
    public var wayNumber: Int { way.number }

    /// A tap on a link in a message of the room on top. True: it is no message of this server, the page opens it
    /// in the browser. False: it is followed here, or something else has taken its place.
    public func follow(link: String, in room: RoomModel) async -> Bool {
        guard let (account, number, since) = setOut(from: room) else { return false }
        let target = await account.linkTarget(link)
        guard way.isOn(number) else { return false }
        guard let target, let asked = AskedRoom(target.target) else {
            way.end()
            return true
        }
        await go(to: asked, message: target.messageId, of: account, number, isOver: true, from: (room, since))
        return false
    }

    /// A tap on a quote in the message `message` of the room on top. `quoted`: the id of what it quotes.
    public func follow(quote quoted: String, of message: String, in room: RoomModel) async {
        guard let (account, number, since) = setOut(from: room) else { return }
        let target = await room.quoteTarget(message, quoted: quoted)
        guard way.isOn(number) else { return }
        guard let target, let asked = AskedRoom(target.target) else {
            way.end()
            return room.reading.show(quoted, isQuote: true, since: since)
        }
        await go(to: asked, message: target.messageId, of: account, number, isOver: true, from: (room, since))
    }

    /// Whatever ran before ends. Nil: the room is not on top.
    private func setOut(from room: RoomModel) -> (AccountModel, Int, ListWishes.Moment)? {
        guard !closed, let path = navigator.path, path.places.last == .chat(room.chat),
            openRooms.model(room.chat) === room, let account = account(path.server)
        else { return nil }
        dropRequest()
        room.reading.stopSeek()
        return (account, way.begin(on: account.id), room.reading.wishes.now)
    }

    /// The room in which the person has set out, and when.
    private typealias Start = (room: RoomModel, since: ListWishes.Moment)

    /// `isOver`: the room comes over those that are open, else in their place.
    private func go(
        to asked: AskedRoom, message: String?, of account: AccountModel, _ number: Int, isOver: Bool,
        from start: Start? = nil
    ) async {
        guard way.isOn(number) else { return }
        if case .id(let rid) = asked, isAtHand(Chat(rid: rid), of: account, isOver: isOver) {
            way.end()
            return arrive(Chat(rid: rid), message: message, of: account, isOver: isOver, from: start)
        }
        way.opens()
        do {
            let opened = try await account.open(asked)
            guard way.isOn(number) else { return opened.close() }
            way.end()
            if !isOver, let room = onTop(opened.chat, of: account) {
                // Only the server knew that the link means it.
                opened.close()
                if let message { room.reading.show(message) }
                return
            }
            arrive(opened.chat, opened, message: message, of: account, isOver: isOver, from: start)
        } catch {
            guard way.isOn(number) else { return }
            way.end()
            if let sentence = RoomLinks.sentence(unopened: error) { messages.post(sentence) }
        }
    }

    /// The model of this room or thread when it is on top and open.
    private func onTop(_ chat: Chat, of account: AccountModel) -> RoomModel? {
        guard navigator.path?.server == account.id, places.last == .chat(chat), let model = openRooms.model(chat),
            model.phase == .open
        else { return nil }
        return model
    }

    /// It is in the list, or open where one comes back to it: one that comes in place of the pages closes them first.
    private func isAtHand(_ chat: Chat, of account: AccountModel, isOver: Bool) -> Bool {
        if isOver, places.contains(.chat(chat)) { return true }
        if case .shown = account.rooms.place(chat.rid) { return true }
        return false
    }

    /// Back to the room where it is open already, else to a new page.
    private func arrive(
        _ chat: Chat, _ opened: OpenedRoom? = nil, message: String?, of account: AccountModel, isOver: Bool,
        from start: Start? = nil
    ) {
        let place = HomePlace.chat(chat)
        // One from outside is entered anew, also when it was among those that are open.
        if !isOver, navigator.path != nil { navigator.path = nil }
        let below = isOver ? places.prefix { $0 != place } : []
        openRooms.bring(opened) {
            navigator.path = HomePath(server: account.id, places: below + [place])
        }
        if case .shown(let row) = account.rooms.place(chat.rid) {
            openRooms.listHas(chat.rid)
            account.rooms.open(row)
        }
        account.rooms.letGo()
        guard let message, let room = openRooms.model(chat) else { return }
        room.reading.show(message, since: start?.room === room ? start?.since : nil)
    }

    /// The app goes to the background: a person who comes back finds the place that they left. What was tapped there
    /// is given up without a word; a link from outside, which cannot be tapped again here, waits.
    func leaveWays() {
        if way.server != nil, let request = way.request { roomRequest = request }
        way.end()
        // What came meanwhile is known only once the core has gone on again.
        endPatience()
        guard case .chat(let chat)? = places.last, let reading = openRooms.model(chat)?.reading else { return }
        if reading.seeks, let request = way.request {
            // The room is there already: only its message is gone to.
            roomRequest = RoomRequest(
                server: request.server, rid: chat.rid, thread: chat.thread, path: nil, message: request.message)
        }
        reading.stopSeek(isLeft: true)
    }

    // From outside

    /// The room that a link names is on top already, with nothing over it: only its message is gone to, once the core
    /// goes on. False: it is another room, or not known to be this one.
    func stays(for request: RoomRequest) -> Bool {
        guard case .home(request.server) = screen, case .chat(let chat)? = places.last,
            let model = openRooms.model(chat),
            let account = account(request.server), !model.reading.isUnderSomething, leave.ask == nil, warning == nil
        else { return false }
        // One that did not open is opened anew.
        guard model.phase == .open || model.phase == .opening else { return false }
        if request.chat != chat {
            let list = account.rooms.latest
            guard case .open(let row) = RoomLinks.decide(request, list: list, loaded: list.loaded, signedIn: true),
                request.chat(in: row.rid) == chat
            else { return false }
        }
        dropRequest()
        waiting = nil
        guard lifecycle.isResumed else {
            roomRequest = request
            return true
        }
        way.passes(on: account.id, for: request)
        if let message = request.message { model.reading.show(message) }
        return true
    }

    /// What is open over the rooms stays while the room of `request` is looked for, and leaves only for it. False:
    /// nothing is open there, something lies over it, or it is not the workspace on screen.
    func keepsPage(for request: RoomRequest?) -> Bool {
        guard let request, case .home(request.server) = screen, let top = places.last,
            let account = account(request.server), !account.signingOut, account.rooms.searchText == nil,
            leave.ask == nil, warning == nil
        else { return false }
        if case .chat(let chat) = top, let reading = openRooms.model(chat)?.reading {
            guard !reading.isUnderSomething, !isRoomCovered else { return false }
            reading.stopSeek()
        }
        return true
    }

    /// Opens the room a link names once the list has it; the server is asked for one that the list lacks. A link
    /// that came under the question whether to leave waits for its end, one from before the core goes on for that, and
    /// one under a sign-out for what becomes of it.
    func followRequest() {
        // A newer link that is being looked at may name another room.
        guard !closed, lifecycle.isResumed, answered == links, leave.ask == nil, let request = roomRequest,
            let account = account(request.server), !account.signingOut
        else { return }
        if stays(for: request) { return }
        let (state, list) = (account.state, account.rooms.latest)
        let isIn = PushRules.isIn(state.phase)
        if request.isFromList { return look(for: request, in: list, of: account, isIn: isIn) }
        watchCalm(state.phase == .signedIn && state.connection == .online && state.sync == .idle)
        // The list stays loaded while the account is away, and does not know yet what came meanwhile.
        let isComplete = list.loaded && isCalm
        switch RoomLinks.decide(request, list: list, loaded: isComplete, signedIn: isIn) {
        case .wait: waitUnderPage(isOnline: state.connection == .online)
        case .open(let row):
            way.passes(on: account.id, for: request)
            roomRequest = nil
            arrive(request.chat(in: row.rid), message: request.message, of: account, isOver: false)
        case .notFound:
            guard let asked = request.asked else {
                roomRequest = nil
                messages.post(L10n.mobile_link_room_not_found)
                return
            }
            // It keeps the number of the wait.
            let number = way.begin(on: account.id, for: request)
            roomRequest = nil
            Task { await go(to: asked, message: request.message, of: account, number, isOver: false) }
        }
    }

    /// The room of a notification. A new conversation comes only with what the server tells after the return, so until
    /// some time has passed the list's lack of it says nothing; then it is given up.
    private func look(for request: RoomRequest, in list: RoomListSnapshot, of account: AccountModel, isIn: Bool) {
        if case .open(let row) = RoomLinks.decide(request, list: list, loaded: list.loaded, signedIn: isIn) {
            way.passes(on: account.id, for: request)
            roomRequest = nil
            return arrive(request.chat(in: row.rid), message: nil, of: account, isOver: false)
        }
        guard isPatienceOver else { return beginPatience() }
        roomRequest = nil
        // Else the account's sign-in is on screen.
        if isIn { messages.post(L10n.mobile_link_room_not_found) }
    }

    /// Without a connection the wait has an end while a page stays: the person goes on there.
    private func waitUnderPage(isOnline: Bool) {
        guard !places.isEmpty, !isOnline else { return endPatience() }
        guard isPatienceOver else { return beginPatience() }
        roomRequest = nil
        messages.post(L10n.mobile_invite_not_connected)
    }

    private func beginPatience() {
        guard patience == nil else { return }
        patience = Task { [weak self, clock] in
            do { try await clock.wait(clock.now() + .seconds(15)) } catch { return }
            guard let self, !Task.isCancelled else { return }
            isPatienceOver = true
            followRequest()
        }
    }

    func endPatience() {
        patience?.cancel()
        patience = nil
        isPatienceOver = false
    }

    /// The state comes before the list of the same change: it must last a moment.
    private func watchCalm(_ isUpToDate: Bool) {
        guard isUpToDate else { return endCalm() }
        guard calm == nil else { return }
        calm = Task { [weak self, clock] in
            do { try await clock.wait(clock.now() + .seconds(1)) } catch { return }
            guard let self, !Task.isCancelled else { return }
            isCalm = true
            followRequest()
        }
    }

    func endCalm() {
        calm?.cancel()
        calm = nil
        isCalm = false
    }

    /// The person goes on in this room (`RoomSurroundings.goesOn`): what is looked for from outside while its page stays
    /// does not take it away any more.
    func goesOn(in chat: Chat, of id: String) {
        guard navigator.path?.server == id, places.last == .chat(chat) else { return }
        let request = roomRequest ?? (way.server == nil ? nil : way.request)
        if request?.isUnderPage == true { dropRequest() }
    }

    /// The person went elsewhere: the link does not take over the screen when the list or the room comes.
    func dropRequest(_ isOf: (String) -> Bool = { _ in true }) {
        if let request = roomRequest, isOf(request.server) { roomRequest = nil }
        if let server = way.server, isOf(server) { way.end() }
    }
}
