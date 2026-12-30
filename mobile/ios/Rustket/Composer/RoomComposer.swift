import RustketCore
import RustketKit

/// What the composer of a room shows, by what its models say.
extension ComposerValue {
    /// `isLarge`: why nothing can be written stands at the list's end then, and the note below it (`RoomEnd`).
    /// `hasList`: messages are shown.
    @MainActor
    init(_ model: RoomModel, isLarge: Bool, hasList: Bool, in texts: Texts) {
        let composer = model.writing.composer
        self.init()
        typing = model.phase == .open ? model.typing.map(texts.resolve) : nil
        if hasList, let words = model.reading.toNewest {
            newest = Newest(label: texts.resolve(words), count: model.reading.below)
        }
        words = Words(
            field: texts.resolve(ComposerLine.placeholder(model.header)), send: texts.resolve(L10n.room_composer_send),
            sendState: Self.state(composer.state).map(texts.resolve),
            hide: texts.resolve(L10n.mobile_composer_hide_keyboard))
        send = composer.state != .ready ? .waits : model.phase == .open && !composer.isDropped ? .on : .off
        (tap, rests) = (model.writing.button, model.writing.restsUntil != nil)
        begun = model.writing.edit.begun
        wantsField = model.writing.wantsField
        let note = model.composerNote
        let failures = model.writing.edit.isOpen ? model.writing.edit.failures : composer.failures
        switch model.isEnded ? nil : ComposerLine.of(model.header) {
        case nil:
            hasField = false
        case .unknown?:
            hasField = false
            keepsPlace = true
        case .field?:
            line = note.map { Line($0, failures: failures, in: texts) }
            chosen = composer.chosen
            if let line = model.writing.edit.line {
                shows(model, line, in: texts)
                return
            }
            also = model.alsoToRoom.map { Also(text: texts.resolve(model.alsoToRoomText), isOn: $0) }
            quotes = composer.quotes.map { quote in
                Bar(
                    id: quote.id, title: texts.resolve(model.name(of: quote)),
                    excerpt: composer.gone.contains(quote.id)
                        ? texts.resolve(L10n.mobile_refusal_message_gone) : quote.words?.excerpt,
                    remove: texts.resolve(model.removal(of: quote)))
            }
        case .question(let why)?:
            hasField = false
            question = Question(
                why: why, yes: texts.resolve(L10n.e2e_ask_agree), waits: model.writing.isAgreeing)
            // At the largest text the question needs the room more than a sentence that only informs.
            let more = isLarge && note?.kind == .locked ? nil : note
            line = Line(
                kind: .instead, text: texts.resolve(ComposerLine.text(of: why)), more: (more?.text).map(texts.resolve),
                id: "composer.question")
        case .closed(let reason)?:
            hasField = false
            if !isLarge {
                line = Line(
                    kind: .instead, text: texts.resolve(reason),
                    more: model.note(behind: reason).map(texts.resolve), id: "room.bottom")
            }
        }
    }

    /// The edit of the message with this line.
    @MainActor
    private mutating func shows(_ model: RoomModel, _ line: String, in texts: Texts) {
        let title = texts.resolve(L10n.room_composer_editing)
        edit = Bar(
            id: line, title: title, excerpt: model.writing.edit.excerpt,
            remove: texts.resolve(L10n.mobile_composer_cancel_edit), isEdit: true)
        words.spokenField = title
        words.send = texts.resolve(L10n.room_composer_save)
        words.sendState = model.isSavingEdit ? texts.resolve(L10n.mobile_settings_saving) : nil
        send = model.isSavingEdit ? .waits : model.canSaveEdit ? .on : .off
    }

    /// Why "Send" waits, by ear.
    private static func state(_ state: ComposerModel.State) -> LocalizedText? {
        switch state {
        case .ready: nil
        case .loading: L10n.mobile_composer_quote_loading
        case .taking: L10n.mobile_room_sending
        case .waiting: L10n.mobile_composer_waits
        }
    }
}

extension ComposerValue.Line {
    fileprivate init(_ note: ComposerNote, failures: Int, in texts: Texts) {
        let text = texts.resolve(note.text)
        switch note.kind {
        case .error: self.init(kind: .error, text: text, number: failures)
        case .loading:
            self.init(kind: .waiting, text: text, cancel: texts.resolve(L10n.room_composer_cancel))
        case .kept: self.init(kind: .note, text: text)
        case .waiting: self.init(kind: .waiting, text: text)
        case .locked: self.init(kind: .note, text: text, givesWay: true)
        }
    }
}

extension RoomModel {
    /// Nobody is signed in any more. The page of a room or a thread that is gone slides away as it was.
    var isEnded: Bool { phase == .closed(L10n.mobile_room_closed_signed_out) }
}
