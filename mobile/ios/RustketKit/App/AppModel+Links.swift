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

    /// A tap on the line of a thread or on "Replied in a thread", and "Reply in thread" of the menu: the thread of the
    /// message `id` in the room on top, at that message when it is a reply. `toWrite`: its field gets the focus once it
    /// can (`RoomWriting.wantsField`). `atMs`: as in `RoomModel.quote`.
    public func openThread(of id: String, in room: RoomModel, toWrite: Bool = false, atMs: Int64? = nil) {
        guard let row = room.newest?.row(id) else {
            if !room.saysGone(id, atMs: atMs) { room.saysNotLoaded(L10n.room_timeline_act_reply_thread) }
            return
        }
        guard let (account, _, _) = setOut(from: room) else { return }
        way.end()
        let opening = ThreadRules.opening(row)
        let chat = Chat(rid: room.rid, thread: opening.thread)
        arrive(
            chat, by: opening.message, message: opening.message == opening.thread ? nil : opening.message,
            atMs: row.tsMs, of: account, isOver: true)
        if toWrite { openRooms.model(chat)?.writing.asksForField() }
    }

    /// The room's button (`RoomModel.threadsButton`): the list of its threads, on "Unread" while some are.
    public func openThreads(of room: RoomModel) {
        guard room.threadsButton != nil, let (account, _, _) = setOut(from: room) else { return }
        navigator.path = HomePath(server: account.id, places: PathRules.listing(room.rid, from: places))
    }

    /// A tap on a row of the list on top: its thread, over the list.
    public func openThread(_ id: String, from list: ThreadListModel) {
        guard !closed, let path = navigator.path, path.places.last == .threads(rid: list.rid),
            openRooms.threads(of: list.rid) === list, list.rows.contains(where: { $0.id == id })
        else { return }
        dropRequest()
        let next = PathRules.choosing(Chat(rid: list.rid, thread: id), from: places)
        navigator.path = HomePath(server: path.server, places: next)
    }

    /// A message that was looked for on the page of `chat` is one of a thread of its room, or of the room and not of the
    /// thread.
    func goes(to found: FoundElsewhere, from chat: Chat, of id: String) {
        guard !closed, navigator.path?.server == id, places.last == .chat(chat), let account = account(id)
        else { return }
        arrive(
            Chat(rid: chat.rid, thread: found.thread), message: found.message, atMs: found.atMs,
            isOfThread: found.isOfThread, of: account, isOver: true)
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

    /// `isOver`: the room comes over those that are open, else in their place. `thread`: of the room, to be opened there.
    private func go(
        to asked: AskedRoom, thread: String? = nil, message: String?, of account: AccountModel, _ number: Int,
        isOver: Bool, from start: Start? = nil
    ) async {
        guard way.isOn(number) else { return }
        // Of the room in whose thread the person is: its message is looked for from there, and nothing closes before.
        if case .id(let rid) = asked, isOver, let message, let start, start.room.rid == rid {
            way.end()
            return start.room.reading.show(message, since: start.since)
        }
        if case .id(let rid) = asked, isAtHand(rid, of: account, isOver: isOver) {
            way.end()
            return arrive(
                Chat(rid: rid, thread: thread), message: message, of: account, isOver: isOver, from: start)
        }
        await enter(
            thread: thread, message: message, of: account, number, isOver: isOver, from: start,
            open: { try await account.open(asked) }, sentence: RoomLinks.sentence(unopened:))
    }

    /// To the direct message with a person, over the rooms that are open.
    func go(to person: CardMessage, of account: AccountModel, _ number: Int) async {
        let open: @MainActor () async throws -> OpenedRoom
        switch person {
        case .room(let rid):
            guard way.isOn(number) else { return }
            if isAtHand(rid, of: account, isOver: true) {
                way.end()
                return arrive(Chat(rid: rid), message: nil, of: account, isOver: true)
            }
            open = { try await account.open(.id(rid)) }
        case .person(let username): open = { try await account.openPerson(username) }
        }
        await enter(
            message: nil, of: account, number, isOver: true, open: open, sentence: CardRules.unopened)
    }

    /// `open`: the server is asked for the room; `sentence`: why it has not come, nil: nothing is said.
    private func enter(
        thread: String? = nil, message: String?, of account: AccountModel, _ number: Int, isOver: Bool,
        from start: Start? = nil, open: @MainActor () async throws -> OpenedRoom,
        sentence: (any Error) -> LocalizedText?
    ) async {
        guard way.isOn(number) else { return }
        way.opens()
        do {
            let opened = try await open()
            guard way.isOn(number) else { return opened.close() }
            way.end()
            let chat = Chat(rid: opened.chat.rid, thread: thread)
            if !isOver, let room = onTop(chat, of: account) {
                // Only the server knew that the link means it.
                opened.close()
                if let message { room.reading.show(message) }
                return
            }
            arrive(chat, opened, message: message, of: account, isOver: isOver, from: start)
        } catch {
            guard way.isOn(number) else { return }
            way.end()
            if let sentence = sentence(error) { messages.post(sentence) }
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
    private func isAtHand(_ rid: String, of account: AccountModel, isOver: Bool) -> Bool {
        if isOver, places.contains(.chat(Chat(rid: rid))) { return true }
        if case .shown = account.rooms.place(rid) { return true }
        return false
    }

    /// Back to the room or the thread where it is open already, else to a new page. `opened`: the room, also for a thread
    /// of it. `opener`: as for `RoomModel`; `atMs`, `isOfThread`: as for `MessageSeek`.
    private func arrive(
        _ chat: Chat, _ opened: OpenedRoom? = nil, by opener: String? = nil, message: String?, atMs: Int64? = nil,
        isOfThread: Bool = false, of account: AccountModel, isOver: Bool, from start: Start? = nil
    ) {
        // One from outside is entered anew, also when it was among those that are open.
        if !isOver, navigator.path != nil { navigator.path = nil }
        let next = PathRules.reaching(chat, from: isOver ? places : [])
        openRooms.bring(opened, by: opener) { navigator.path = HomePath(server: account.id, places: next) }
        if case .shown(let row) = account.rooms.place(chat.rid) {
            openRooms.listHas(chat.rid)
            account.rooms.open(row)
        }
        account.rooms.letGo()
        guard let message, let room = openRooms.model(chat) else { return }
        room.reading.show(
            message, atMs: atMs, isOfThread: isOfThread, since: start?.room === room ? start?.since : nil)
    }

    /// The app goes to the background: a person who comes back finds the place that they left. What was tapped there
    /// is given up without a word; a link from outside, which cannot be tapped again here, waits.
    func leaveWays() {
        if way.server != nil, let request = way.request { roomRequest = request }
        way.end()
        // What came meanwhile is known only once the core has gone on again.
        endPatience()
        guard case .chat(let chat)? = places.last, let room = openRooms.model(chat) else { return }
        // Who comes back has not asked for the keyboard just now.
        room.writing.fieldHasFocus()
        // Nobody can say when it comes, and nothing is told of it: its room is there.
        let isComing = chat.thread != nil && room.phase == .opening
        if room.reading.seeks || isComing, let request = way.request {
            // The room is there already: only its message or its thread is gone to.
            roomRequest =
                request.isFromList
                ? RoomRequest(server: request.server, room: chat.rid, thread: chat.thread)
                : RoomRequest(
                    server: request.server, rid: chat.rid, thread: chat.thread, path: nil, message: request.message)
        }
        room.reading.stopSeek(isLeft: true)
        if isComing, let path = navigator.path {
            navigator.path = HomePath(server: path.server, places: path.places.dropLast())
        }
    }

    // From outside

    /// The room that a link names is on top already, with nothing over it: only its message is gone to, once the core
    /// goes on. False: it is another room, or not known to be this one.
    func stays(for request: RoomRequest) -> Bool {
        guard case .home(request.server) = screen, case .chat(let chat)? = places.last,
            let model = openRooms.model(chat),
            let account = account(request.server), !model.reading.isUnderSomething,
            model.viewer == nil, model.files.handed == nil, leave.ask == nil, warning == nil, keysPage == nil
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
            leave.ask == nil, warning == nil, keysPage == nil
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
            let thread = request.chat?.thread
            Task {
                await go(
                    to: asked, thread: thread, message: request.message, of: account, number, isOver: false)
            }
        }
    }

    /// The room of a notification, with its thread. A new conversation comes only with what the server tells after the
    /// return, so until some time has passed the list's lack of it says nothing; then it is given up.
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

    /// The person goes on in this page (`RoomSurroundings.goesOn`): what is looked for from outside while its page
    /// stays does not take it away any more.
    func goesOn(at place: HomePlace, of id: String) {
        guard navigator.path?.server == id, places.last == place else { return }
        let request = roomRequest ?? (way.server == nil ? nil : way.request)
        if request?.isUnderPage == true { dropRequest() }
    }

    /// The person went elsewhere: the link does not take over the screen when the list or the room comes.
    func dropRequest(_ isOf: (String) -> Bool = { _ in true }) {
        if let request = roomRequest, isOf(request.server) { roomRequest = nil }
        if let server = way.server, isOf(server) { way.end() }
    }
}
