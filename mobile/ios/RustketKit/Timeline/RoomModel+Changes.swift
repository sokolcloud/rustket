import RustketCore

/// What the person does with a message on the server, and what its menu has.
extension RoomModel {
    /// What the core has listed for a message as it was then.
    struct KnownActions: Unprinted {
        let message: String
        let revision: UInt64?
        let actions: [MessageAction]
    }

    /// What is on its way of the message. Its row holds it.
    public func state(of id: String) -> MessageState { changes.state(rid, id) }

    /// False: nothing was asked for, since the room is not open or the same is on its way.
    @discardableResult
    public func change(_ id: String, _ change: MessageChange) -> Bool {
        guard let calls, let newest else { return false }
        around.goesOn()
        known = nil
        return changes.begin(change, of: id, in: calls, named: newest.header.name)
    }

    public var canReact: Bool { newest?.header.canReact == true }

    /// A tap on a chip: sets or takes back the person's own, or shows who where nobody can react.
    public func tap(_ chip: ReactionChip, of id: String) {
        guard canReact else { return showWho(id) }
        change(id, chip.change)
    }

    /// An emoji of the picker: a second time it is taken back.
    public func pick(_ emoji: String, for id: String) {
        for one in QuickRules.row(reactions(id), of: [emoji]) { change(id, one.change) }
    }

    /// Before the page goes, which it does at once: nothing of the room counts as seen from now on. False: it stays.
    func markUnread(_ id: String) -> Bool {
        guard phase == .open, newest != nil else { return false }
        reading.leaves()
        around.unseen()
        change(id, .markUnread)
        return true
    }

    /// Gives the message's link to the pasteboard, `put`, and says so.
    public func copyLink(_ id: String, put: @escaping @MainActor (String) -> Void) {
        guard let calls else { return }
        Task { [weak self, tracker, log] in
            do {
                let link = try await tracker.run { try await calls.messageLink(id) }
                guard let self, self.calls != nil else { return }
                put(link)
                around.tell(L10n.room_timeline_link_copied)
            } catch {
                log("link not made: \(ErrorName.of(error))")
                guard let self, self.calls != nil, !ChangeFailure.isEnd(error) else { return }
                let action = L10n.room_timeline_act_copy_link
                around.tell(
                    error is FfiError
                        ? ChangeFailure.text(action, ChangeFailure.why(error, send: newest?.header.send))
                        : L10n.room_timeline_action_failed(action: action))
            }
        }
    }

    /// The menu of a message as it is drawn, asked for with each opening. The one before gets no answer any more.
    public func openMenu(_ id: String) -> MenuOpening {
        around.goesOn()
        opening?.end()
        let own = drawnFace(id)?.choices ?? .none
        let revision = newest?.rows.first { $0.id == id }?.revision
        if known?.message != id || known?.revision != revision { known = nil }
        let next = MenuOpening(id, MenuRules.menu(known?.actions ?? [], own: own, reactions: reactions(id)))
        opening = next
        guard let calls, own.more else {
            next.end(next.menu)
            return next
        }
        Task { [weak self, weak next, tracker, log] in
            do {
                let actions = try await tracker.run { try await calls.messageActions(id) }
                guard let self else { return }
                if let next, next === opening {
                    known = KnownActions(message: id, revision: revision, actions: actions)
                }
                next?.end(MenuRules.menu(actions, own: own, reactions: reactions(id)))
            } catch {
                log("menu not filled: \(ErrorName.of(error))")
                next?.end(failure: ChangeFailure.why(error, send: calls.snapshot().header.send))
            }
        }
        return next
    }

    /// Opens "who reacted".
    public func showWho(_ id: String) {
        guard let calls else { return }
        around.goesOn()
        let row = newest?.rows.first { $0.id == id }
        lay(
            .reacted(ReactedModel((id, row?.revision), calls: calls, tracker: tracker, log: log)), id,
            atMs: row?.tsMs)
    }

    /// With each timeline that has rows.
    func followWho() {
        guard let who, let row = newest?.rows.first(where: { $0.id == who.message }) else { return }
        who.take(revision: row.revision)
    }

    /// The emoji of the picker, with those marked that the person has given.
    public func picks(_ emoji: [String], for id: String) -> [QuickReaction] { QuickRules.row(reactions(id), of: emoji) }

    /// A tap on one of the menu or the picker.
    public func react(_ reaction: QuickReaction, to id: String) { change(id, reaction.change) }

    private func reactions(_ id: String) -> [ReactionStub] { newest?.rows.first { $0.id == id }?.reactions ?? [] }
}
