import RustketCore
import RustketKit

/// What the composer of a room shows, by what its models say.
extension ComposerValue {
    /// `isLarge`: why nothing can be written is the list's last line then. `hasList`: messages are shown.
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
        let note = model.composerNote
        switch model.isEnded ? nil : ComposerLine.of(model.header) {
        case nil:
            hasField = false
        case .unknown?:
            hasField = false
            keepsPlace = true
        case .field?:
            line = note.map { Line($0, failures: composer.failures, in: texts) }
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
            // Why the text came back may be the same.
            let more = note?.text == reason ? nil : note
            guard isLarge else {
                line = Line(
                    kind: .instead, text: texts.resolve(reason), more: (more?.text).map(texts.resolve),
                    id: "room.bottom")
                break
            }
            // The list's last line tells of the locked messages too.
            if let more, more.kind != .locked { line = Line(more, failures: composer.failures, in: texts) }
        }
    }

    /// Why "Send" waits, by ear.
    private static func state(_ state: ComposerModel.State) -> LocalizedText? {
        switch state {
        case .ready: nil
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
        case .kept: self.init(kind: .note, text: text)
        case .waiting: self.init(kind: .waiting, text: text)
        case .locked: self.init(kind: .note, text: text, givesWay: true)
        }
    }
}

extension RoomModel {
    /// Nobody is signed in any more. The page of a room that is gone slides away as it was.
    fileprivate var isEnded: Bool {
        guard case .closed(let sentence) = phase else { return false }
        return sentence != L10n.mobile_room_closed_gone
    }
}
