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

    /// False: nothing was asked for, since the room is not open, the same is on its way, or the message is not loaded,
    /// which is said. Nor is `.markUnread`, for which the page has to go: `AppModel.markUnread`. `atMs`: the message's
    /// time, by whoever offered the choice.
    @discardableResult
    public func change(_ id: String, _ change: MessageChange, atMs: Int64? = nil) -> Bool {
        if case .follow(let on) = change { return follow(on, threadOf: id, atMs: atMs) }
        return change != .markUnread && begin(change, of: id, atMs: atMs)
    }

    private func begin(_ change: MessageChange, of id: String, atMs: Int64? = nil) -> Bool {
        guard let calls, let newest else { return false }
        around.goesOn()
        known = nil
        let atMs = atMs ?? time(of: id)
        // The core would call it gone. "Mark unread" has a sentence of its own.
        if change != .markUnread, newest.standing(id, atMs: atMs) == .notLoaded {
            saysNotLoaded(change.name)
            return false
        }
        if change == .delete {
            writing.edit.deletes(id)
            around.deletes(id)
        }
        return changes.begin(change, of: id, atMs: atMs, in: calls, named: newest.header.name)
    }

    /// "Follow thread" and "Unfollow thread" of a message. Nothing is shown before the server has it, and of each thread
    /// one is asked for at a time. False: as for `change`.
    @discardableResult
    public func follow(_ on: Bool, threadOf id: String, atMs: Int64? = nil) -> Bool {
        guard let calls, let newest else { return false }
        around.goesOn()
        known = nil
        guard let row = newest.row(id) else {
            // The bell is there also without the thread's first message.
            guard id == chat.thread else {
                if !saysGone(id, atMs: atMs) { saysNotLoaded(MessageChange.follow(on).name) }
                return false
            }
            return changes.begin(.follow(on), of: id, in: calls, named: newest.header.name)
        }
        return changes.begin(
            .follow(on), of: ThreadRules.opening(row).thread, by: id, atMs: row.tsMs, in: calls,
            named: newest.header.name)
    }

    /// The bell of this thread; nil: there is none.
    public var bell: ThreadBell? {
        guard let id = chat.thread, let thread else { return nil }
        return ThreadRules.bell(thread.following, isBusy: state(of: id).isUnderWay(.follow))
    }

    /// What the bell offers, chosen.
    public func ring(_ entry: MenuEntry) {
        guard let id = chat.thread, let bell, !bell.isBusy, bell.offers.contains(entry) else { return }
        follow(entry == .follow, threadOf: id)
    }

    /// The message is there and only not loaded: this was not done.
    func saysNotLoaded(_ action: LocalizedText) { around.tell(L10n.room_timeline_action_failed(action: action)) }

    public var canReact: Bool { newest?.header.canReact == true }

    /// A finger that taps twice means one change: where the server is quick, the second tap would take it back, or find
    /// another reaction in the place of the first, also one of another message.
    static let doubleTap = Duration.milliseconds(500)

    /// A tap on a chip, of a row or in "who reacted": sets or takes back the person's own, or shows who where nobody can
    /// react. For a moment after one that has asked for something no other does anything.
    public func tap(_ chip: ReactionChip, of id: String) {
        guard canReact else { return showWho(id) }
        let now = around.clock.now()
        if let tappedAt, now - tappedAt < Self.doubleTap { return }
        if change(id, chip.change) { tappedAt = now }
    }

    /// Before the page goes, which it does at once: nothing of the room counts as seen from now on. False: it stays.
    func markUnread(_ id: String) -> Bool {
        guard phase == .open, newest != nil else { return false }
        reading.leaves()
        around.unseen()
        _ = begin(.markUnread, of: id)
        return true
    }

    /// Gives the message's link to the pasteboard, `put`, and says so. Not once the room was left: the person may have
    /// copied something else by then. That there is no link is said wherever they are, unless the session has ended.
    public func copyLink(_ id: String, put: @escaping @MainActor (String) -> Void) {
        guard let calls, let newest else { return }
        let (atMs, name, session) = (time(of: id), newest.header.name, changes.session)
        Task { [weak self, weak changes, around, tracker, log] in
            do {
                let link = try await tracker.run { try await calls.messageLink(id) }
                guard let self, self.calls != nil else { return }
                put(link)
                around.tell(L10n.room_timeline_link_copied)
            } catch {
                log("link not made: \(ErrorName.of(error))")
                guard let session, changes?.session == session, !ChangeFailure.isEnd(error) else { return }
                let (action, now) = (L10n.room_timeline_act_copy_link, calls.snapshot())
                let isNotLoaded = ChangeFailure.isGone(error) && now.standing(id, atMs: atMs) == .notLoaded
                around.tell(
                    error is FfiError && !isNotLoaded
                        ? ChangeFailure.text(action, ChangeFailure.why(error, send: now.header.send))
                        : L10n.room_timeline_action_failed(action: action), of: name)
            }
        }
    }

    /// The menu of a message as it is drawn, asked for with each opening. The one before gets no answer any more.
    public func openMenu(_ id: String) -> MenuOpening {
        around.goesOn()
        opening?.end()
        let own = drawnFace(id)?.choices ?? .none
        let revision = newest?.row(id)?.revision
        if known?.message != id || known?.revision != revision { known = nil }
        let first = MenuRules.menu(
            known?.actions ?? [], own: own, reactions: reactions(id), line: ComposerLine.ofRows(newest?.header),
            isInThread: chat.thread != nil)
        let next = MenuOpening(id, first)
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
                let line = ComposerLine.ofRows(newest?.header)
                next?.end(
                    MenuRules.menu(
                        actions, own: own, reactions: reactions(id), line: line, isInThread: chat.thread != nil))
            } catch {
                log("menu not filled: \(ErrorName.of(error))")
                next?.end(failure: ChangeFailure.why(error, send: calls.snapshot().header.send))
            }
        }
        return next
    }

    /// Opens "who reacted".
    public func showWho(_ id: String, atMs: Int64? = nil) {
        guard let calls else { return }
        around.goesOn()
        let atMs = atMs ?? time(of: id)
        if newest?.standing(id, atMs: atMs) == .notLoaded { return saysNotLoaded(L10n.room_timeline_act_reactions) }
        let revision = newest?.row(id)?.revision
        lay(
            .reacted(ReactedModel((id, revision, atMs), calls: calls, tracker: tracker, log: log)), id, atMs: atMs)
    }

    /// With each timeline that has rows.
    func followWho() {
        guard let who, let row = newest?.row(who.message) else { return }
        who.take(revision: row.revision)
    }

    /// The emoji of the picker, with those marked that the person has given.
    public func picks(_ emoji: [String], for id: String) -> [QuickReaction] { QuickRules.row(reactions(id), of: emoji) }

    /// A tap on one of the menu or the picker: what its mark showed when it was drawn, whatever has come since.
    public func react(_ reaction: QuickReaction, to id: String, atMs: Int64? = nil) {
        change(id, reaction.change, atMs: atMs)
    }

    private func reactions(_ id: String) -> [ReactionStub] { newest?.row(id)?.reactions ?? [] }
}
