import RustketCore

/// The edit of a message. What it is like says `writing.edit`.
extension RoomModel: EditRoom {
    /// The person's choice "Edit" on a row; `atMs` as in `quote`. The field is the edit's once its text has come.
    public func edit(_ id: String, atMs: Int64? = nil) {
        guard phase == .open, mayEdit else { return }
        around.goesOn()
        let atMs = newest?.rows.first { $0.id == id }?.tsMs ?? atMs
        if isDeleted(id, atMs: atMs) { return around.tell(L10n.mobile_refusal_message_gone) }
        writing.edit.begin(id, atMs: atMs)
    }

    /// "Cancel editing". What is changed is thrown away only after a yes to `writing.edit.question`.
    public func endEdit() {
        around.goesOn()
        writing.edit.end()
    }

    /// The answer to the question with this id.
    public func answer(_ question: EditQuestion.ID, yes: Bool) { writing.edit.answer(question, yes) }

    /// "Save" where the field has nothing to give away (`RoomField.sent`), as it is blank: whether the message is to be
    /// deleted is asked then. `tap`: as there.
    public func saveEdit(for tap: FieldTap?) {
        guard writing.takes(tap) else { return }
        around.goesOn()
        writing.edit.save()
    }

    /// The button "Save" does something.
    public var canSaveEdit: Bool {
        let edit = writing.edit
        guard phase == .open, let message = edit.message, !edit.isSaving, writing.restsUntil == nil
        else { return false }
        // Of an edit of the same message that was given up while it was saved.
        return !state(of: message).isUnderWay(.edit)
    }

    private var mayEdit: Bool { ComposerLine.of(newest?.header) == .field }

    func askSource(_ id: String, atMs: Int64?, _ number: Int) {
        guard let calls else { return }
        Task { [weak self, tracker, log] in
            do {
                let source = try await tracker.run { try await calls.editSource(id) }
                guard let self else { return }
                writing.edit.opens(id, source, atMs: atMs, number, may: mayEdit)
            } catch {
                log("edit not begun: \(ErrorName.of(error))")
                guard let self, writing.edit.isAsked(number) else { return }
                let message = Quote(id: id, atMs: atMs, words: nil)
                let end = EditEnd.refused(error, send: newest?.header.send, message) { calls.snapshot() }
                if let told = end.told(isOpen: true), let newest {
                    around.tell(around.isOnTop() ? told : around.inRoom(newest.header.name, told))
                }
            }
        }
    }

    func save(
        _ text: String, of message: Quote, base: String?, isWanted: @escaping @MainActor () -> Bool,
        ended: @escaping @MainActor (EditEnd) -> Bool
    ) -> Bool {
        guard let calls, let newest, !state(of: message.id).isUnderWay(.edit) else { return false }
        let (around, name, now) = (around, newest.header.name, calls.snapshot())
        let tell: @MainActor (EditEnd, (any Error)?) -> Void = { end, error in
            let isOpen = ended(end)
            // Over the field the person reads it.
            if isOpen, around.isOnTop() { return }
            if let error, ChangeFailure.isEnd(error) { return }
            guard let told = end.told(isOpen: isOpen) else { return }
            around.tell(around.isOnTop() ? told : around.inRoom(name, told))
        }
        // The core edits only what is loaded. Of a room that is encrypted by now it is not asked at all.
        guard QuoteRules.needPages([message], in: now), !ComposerLine.refusesPlainText(now.header) else {
            return ask(text, of: message, base: base, tell)
        }
        Task { [weak self, pages = writing.editPages] in
            let end = await pages.load([message], since: now)
            guard isWanted() else { return }
            if end == .loaded, self?.ask(text, of: message, base: base, tell) == true { return }
            tell(.notLoaded, nil)
        }
        return true
    }

    private func ask(
        _ text: String, of message: Quote, base: String?, _ tell: @escaping @MainActor (EditEnd, (any Error)?) -> Void
    ) -> Bool {
        guard let calls, let newest else { return false }
        return changes.begin(.edit(text, base: base), of: message.id, in: calls, named: newest.header.name) {
            tell(EditEnd($0, send: $1, message) { calls.snapshot() }, $0)
        }
    }

    func delete(_ message: String) { change(message, .delete) }

    func mayGoOn(with next: EditNext) -> Bool {
        switch next {
        case .quote(let id, let atMs): return mayQuote(id, atMs: atMs)
        case .edit(let id, _, let atMs):
            guard mayEdit else { return false }
            guard isDeleted(id, atMs: atMs) else { return true }
            around.tell(L10n.mobile_refusal_message_gone)
            return false
        }
    }

    func quoteNow(_ id: String, atMs: Int64?) { quote(id, atMs: atMs) }

    func acts() { around.goesOn() }
}

@MainActor
extension RoomSurroundings {
    /// A sentence of the room `name` where its page is not on top.
    fileprivate func inRoom(_ name: String, _ sentence: LocalizedText) -> LocalizedText {
        L10n.mobile_notice_in_room(room: named(name), text: sentence)
    }
}
