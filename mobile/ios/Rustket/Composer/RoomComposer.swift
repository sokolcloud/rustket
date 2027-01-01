import RustketCore
import RustketKit

/// What the composer of a room shows, by what its models say.
extension ComposerValue {
    /// `isLarge`: why nothing can be written stands at the list's end then, and the note below it (`RoomEnd`).
    /// `hasList`: messages are shown. `sizes`: how a size is written.
    @MainActor
    init(_ model: RoomModel, isLarge: Bool, hasList: Bool, keys: EncryptionModel, in texts: Texts, sizes: RowContext?) {
        let composer = model.writing.composer
        self.init()
        typing = model.phase == .open ? model.typing.map(texts.resolve) : nil
        if hasList, let words = model.reading.toNewest {
            newest = Newest(label: texts.resolve(words), count: model.reading.below)
        }
        words = Words(
            field: texts.resolve(ComposerLine.placeholder(model.header, isThread: model.chat.thread != nil)),
            send: texts.resolve(L10n.room_composer_send),
            sendState: Self.state(composer.state).map(texts.resolve),
            hide: texts.resolve(L10n.mobile_composer_hide_keyboard))
        send = composer.state != .ready ? .waits : model.phase == .open && !composer.isDropped ? .on : .off
        hasRing = composer.hasRing
        (tap, rests) = (model.writing.button, model.writing.restsUntil != nil)
        uploads = sizes.map { sizes in model.uploads.still.map { Upload($0, in: texts, sizes) } } ?? []
        begun = model.writing.edit.begun
        wantsField = model.writing.wantsField
        let note = model.composerNote
        let failures = model.writing.edit.isOpen ? model.writing.edit.failures : composer.failures
        switch model.isEnded ? nil : model.writing.line {
        case nil:
            hasField = false
        case .unknown?:
            hasField = false
            keepsPlace = true
            keepsAttachPlace = !model.writing.edit.isOpen
        case .field?, .held?:
            mark = model.writing.mark.map { Mark(isClosed: $0.isClosed, words: texts.resolve($0.words)) }
            if model.writing.line == .held, send == .on { send = .off }
            line = note.map { Line($0, failures: failures, in: texts) }
            chosen = composer.chosen
            if let line = model.writing.edit.line {
                shows(model, line, in: texts)
                return
            }
            if model.mayAttach { attach = Attach(in: texts) }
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
            line = Line(
                kind: .instead, text: texts.resolve(ComposerLine.text(of: why)), more: (note?.text).map(texts.resolve),
                id: "composer.question")
        case .closed(let reason)?:
            hasField = false
            if !isLarge {
                line = Line(
                    kind: .instead, text: texts.resolve(reason),
                    more: model.note(behind: reason).map(texts.resolve), id: "room.bottom",
                    button: KeysButton(model.header, keys).map {
                        Line.Button(text: texts.resolve($0.words), takesTap: $0.takesTap)
                    })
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
        hasRing = model.hasEditRing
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

extension ComposerValue.Attach {
    @MainActor
    fileprivate init(in texts: Texts) {
        name = texts.resolve(L10n.mobile_attach_button)
        photos = texts.resolve(L10n.mobile_attach_photos)
        files = texts.resolve(L10n.mobile_attach_files)
        camera = FileChooser.camera.isThere ? texts.resolve(L10n.mobile_attach_camera) : nil
    }
}

extension ComposerValue.Upload {
    fileprivate init(_ line: UploadLine, in texts: Texts, _ sizes: RowContext) {
        (id, name, shows) = (line.id, line.name, line.shows)
        text = shows == .progress ? nil : line.text(in: sizes).map(texts.resolve)
        behind = line.behind.map(texts.resolve)
        busy = line.isBusy ? texts.resolve(L10n.mobile_details_busy) : nil
        guard shows == .failed else {
            let cancel = texts.resolve(L10n.mobile_uploads_cancel(name: line.name))
            end = Button(text: cancel, spoken: cancel)
            return
        }
        end = Button(
            text: texts.resolve(L10n.room_timeline_discard),
            spoken: texts.resolve(L10n.mobile_uploads_discard(name: line.name)))
        if !line.asks {
            retry = Button(
                text: texts.resolve(L10n.room_timeline_retry),
                spoken: texts.resolve(L10n.mobile_uploads_retry(name: line.name)))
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
        case .refused, .kept, .keys: self.init(kind: .note, text: text)
        case .waiting: self.init(kind: .waiting, text: text)
        }
    }
}

extension RoomModel {
    /// Nobody is signed in any more. The page of a room or a thread that is gone slides away as it was.
    var isEnded: Bool { phase == .closed(L10n.mobile_room_closed_signed_out) }
}
