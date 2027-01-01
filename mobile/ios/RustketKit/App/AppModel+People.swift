import RustketCore

/// The card of a person and the report, over the room on top.
extension AppModel {
    /// Of the workspace on screen: what lies over its page is `People.over`.
    public var people: People? { selectedAccount?.people }

    /// The author of a message, by `RowAuthor.id`.
    public func openCard(ofAuthor id: String, in room: RoomModel) { openCard(.id(userId: id), in: room) }

    /// By a user name: of a mention (`RichRun.person`), or of who has reacted.
    public func openCard(named username: String, in room: RoomModel) {
        if !username.isEmpty { openCard(.username(username: username), in: room) }
    }

    /// The other one of a direct message.
    public func openPartner(of room: RoomModel) {
        if let partner = room.partner { openCard(named: partner, in: room) }
    }

    private func openCard(_ who: UserRef, in room: RoomModel) {
        guard let account = account(over: room) else { return }
        makeWay(in: room)
        account.people.openCard(who, in: room)
    }

    /// "Report" in the menu of a message.
    public func report(message id: String, in room: RoomModel) { openReport(.message(id), in: room) }

    /// "Report user" there.
    public func report(authorOf id: String, in room: RoomModel) {
        openReport(.author(of: room.newest?.rows.first { $0.id == id }, id), in: room)
    }

    private func openReport(_ about: ReportAbout, in room: RoomModel) {
        guard let account = account(over: room) else { return }
        makeWay(in: room)
        account.people.openReport(about, in: PersonRoom(room))
    }

    /// "Report user" on a card, in the place of which the sheet comes.
    public func report(from card: CardModel) {
        guard !closed, let people, people.card === card, card.takesTap, let person = card.core, person.canReport
        else { return }
        people.openReport(.person(person), in: card.place)
    }

    /// "Message" on a card: the only place that opens a direct message with a person. The card goes first, and a second
    /// tap finds it gone.
    public func write(to card: CardModel) {
        guard !closed, let account = selectedAccount, account.people.card === card, let person = card.core,
            let message = CardRules.message(person)
        else { return }
        account.people.closeOver()
        endWays()
        let number = way.begin(on: account.id)
        Task { await go(to: message, of: account, number) }
    }

    /// Nothing else lies over the room, and nothing takes its page away later, with what is written there. A question of
    /// an edit waits.
    private func makeWay(in room: RoomModel) {
        endWays()
        room.writing.fieldHasFocus()
        room.laid = nil
        room.closeViewer()
        // Nor does one come that is still loading.
        room.files.goesOn()
        room.files.close()
    }

    /// No room is waited for any more, and no message is looked for on the page on top.
    func endWays() {
        dropRequest()
        if case .chat(let chat)? = places.last { openRooms.model(chat)?.reading.stopSeek() }
    }

    /// Of the page when it is the one on screen. Nil also while files are chosen for it: those are not let go of for a
    /// card, and only one of the two can lie there.
    func account(over room: RoomModel) -> AccountModel? {
        guard !closed, keysPage == nil, !room.sheet.isOpen, !room.isUnderSystem, let path = navigator.path,
            path.places.last == .chat(room.chat), openRooms.model(room.chat) === room, screen == .home(id: path.server)
        else { return nil }
        return account(path.server)
    }

    /// What was opened about a person goes with the page on top.
    func closePeople() { for account in accounts { account.people.closeOver() } }
}

extension RoomModel {
    /// The user name of the other one of a direct message, whose card its title opens. Nil: it has no such title.
    public var partner: String? {
        guard let row = around.row(), row.kind == .direct, !row.roomName.isEmpty else { return nil }
        return row.roomName
    }
}
