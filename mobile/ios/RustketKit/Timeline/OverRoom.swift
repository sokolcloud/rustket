import RustketCore

/// What lies over the messages of a room: never more than one, always of one message, and no longer than that.
public struct OverRoom: Sendable, Unprinted {
    public enum Kind: Sendable, Unprinted {
        /// The page "Select text…".
        case text(MessageText)
        /// All that can be done with the message.
        case entries(MenuOpening)
        case picker
        case reacted(ReactedModel)
        /// The question before it is deleted.
        case delete
        /// What the edit of a message asks.
        case edit(EditQuestion)

        fileprivate var needsRow: Bool {
            switch self {
            case .text, .reacted, .edit: false
            case .entries, .picker, .delete: true
            }
        }
    }

    /// Another one each time, also for the same message.
    public let number: Int
    public let message: String
    public let atMs: Int64?
    public let kind: Kind

    /// Of the message.
    public var line: String { TimelineLines.id(ofMessage: message) }
}

extension RoomModel {
    /// What lies over the messages, beside the viewer and a file (`isCovered`). A question of the edit waits until
    /// nothing else does.
    public var over: OverRoom? { laid ?? (viewer == nil && files.handed == nil ? asked : nil) }

    /// The line of a message in the list.
    public static func line(ofMessage id: String) -> String { TimelineLines.id(ofMessage: id) }

    /// A person's card or a report lies over the page, or is about to.
    public var isUnderPerson: Bool { around.isUnderPerson() }

    /// Not on the page that slides away from under another one of this room.
    private var asked: OverRoom? {
        let edit = writing.edit
        guard edit.room === self, !around.isUnderPerson(), let question = edit.question,
            let message = question.next?.message ?? edit.message
        else { return nil }
        let atMs = message == edit.message ? edit.atMs : nil
        return OverRoom(number: question.over, message: message, atMs: atMs, kind: .edit(question))
    }

    /// The message whose text has a page of its own, "Select text…". Nil: there is no page.
    public var selecting: MessageText? { if case .text(let text)? = over?.kind { text } else { nil } }

    /// "Who reacted" over the room. Nil: it is not open.
    public var who: ReactedModel? { if case .reacted(let who)? = over?.kind { who } else { nil } }

    /// In place of what was there, but never beside a card or a report.
    func lay(_ kind: OverRoom.Kind, _ id: String, atMs: Int64?) {
        guard !around.isUnderPerson() else { return }
        overs += 1
        viewer = nil
        files.close()
        // The keyboard would open late, when this has gone.
        writing.fieldHasFocus()
        laid = OverRoom(number: overs, message: id, atMs: atMs, kind: kind)
    }

    /// The person has closed it, or something else has taken it away. `number`: only this one, else also what waits.
    public func closeOver(_ number: Int? = nil) {
        if let laid, number == nil || laid.number == number { self.laid = nil }
        if number == nil {
            files.close()
            closeViewer()
        }
        guard writing.edit.room === self, let question = writing.edit.question else { return }
        if number == nil || question.over == number { answer(question.id, yes: false) }
    }

    /// With each timeline that has rows. It stays as it was opened, whatever comes, but not longer than its message;
    /// what asks something of the message not longer than its row, for without that the core does nothing.
    func dropOver() {
        guard let laid, let newest else { return }
        switch newest.standing(laid.message, atMs: laid.atMs) {
        case .there: break
        case .deleted: self.laid = nil
        case .notLoaded: if laid.kind.needsRow { self.laid = nil }
        }
    }

    /// The menu of a message as a sheet. `opening`: the one that its system's menu was opened with, whose answer may
    /// have come late, or is still to come.
    public func showMenu(_ id: String, atMs: Int64? = nil, with opening: MenuOpening? = nil) {
        guard isThere, !saysGone(id, atMs: atMs), hasRow(id) else { return }
        let old = opening.flatMap { $0.message == id && $0.mayFill ? $0 : nil }
        lay(.entries(old ?? openMenu(id)), id, atMs: atMs ?? self.atMs(id))
    }

    /// All emoji to react with.
    public func showPicker(_ id: String, atMs: Int64? = nil) {
        guard isThere, !saysGone(id, atMs: atMs) else { return }
        guard hasRow(id) else { return saysNotLoaded(L10n.room_timeline_act_react) }
        around.goesOn()
        lay(.picker, id, atMs: atMs ?? self.atMs(id))
    }

    /// The question before a message is deleted.
    public func askDelete(_ id: String, atMs: Int64? = nil) {
        guard isThere, !saysGone(id, atMs: atMs) else { return }
        guard hasRow(id) else { return saysNotLoaded(MessageChange.delete.name) }
        around.goesOn()
        writing.edit.deletionIsAsked(id)
        lay(.delete, id, atMs: atMs ?? self.atMs(id))
    }

    /// The yes to the question of this number, once.
    public func confirmDelete(_ number: Int) {
        guard let laid, laid.number == number, case .delete = laid.kind else { return }
        self.laid = nil
        change(laid.message, .delete, atMs: laid.atMs)
    }

    /// A page that is left keeps its phase.
    private var isThere: Bool { calls != nil && phase == .open }

    private func hasRow(_ id: String) -> Bool { newest?.row(id) != nil }

    /// Of the row that the core has now.
    func atMs(_ id: String) -> Int64? { newest?.row(id)?.tsMs }
}
