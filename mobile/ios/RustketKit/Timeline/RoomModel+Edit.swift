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
    /// deleted is asked then.
    public func saveEdit() {
        around.goesOn()
        writing.edit.save()
    }

    /// The button "Save" does something.
    public var canSaveEdit: Bool {
        let edit = writing.edit
        guard phase == .open, let message = edit.message, !edit.isSaving else { return false }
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
        _ text: String, of message: Quote, base: String?, ended: @escaping @MainActor (EditEnd) -> Bool
    ) -> Bool {
        guard let calls, let newest else { return false }
        let (around, name) = (around, newest.header.name)
        return changes.begin(.edit(text, base: base), of: message.id, in: calls, named: name) { error, send in
            let end = EditEnd(error, send: send, message) { calls.snapshot() }
            let isOpen = ended(end)
            // Over the field the person reads it.
            if isOpen, around.isOnTop() { return }
            if let error, ChangeFailure.isEnd(error) { return }
            guard let told = end.told(isOpen: isOpen) else { return }
            around.tell(around.isOnTop() ? told : around.inRoom(name, told))
        }
    }

    func delete(_ message: String) { change(message, .delete) }

    func goOn(with next: EditNext) {
        switch next {
        case .edit(let id, let atMs): edit(id, atMs: atMs)
        case .quote(let id, let atMs): quote(id, atMs: atMs)
        }
    }

    func acts() { around.goesOn() }
}

@MainActor
extension RoomSurroundings {
    /// A sentence of the room `name` where its page is not on top.
    fileprivate func inRoom(_ name: String, _ sentence: LocalizedText) -> LocalizedText {
        L10n.mobile_notice_in_room(room: named(name), text: sentence)
    }
}
