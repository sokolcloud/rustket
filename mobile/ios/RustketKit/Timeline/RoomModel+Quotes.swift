import RustketCore

/// The text of a message, for the pasteboard or for the page on which a part of it is selected.
public struct MessageText: Equatable, Sendable, Unprinted {
    let id: String
    let atMs: Int64
    /// As the row shows it; empty when nobody is named.
    public let author: String
    public let words: String
    /// The message came encrypted, or is to go out so and is not sent: a copy goes to none of the person's other devices.
    public let staysHere: Bool
    /// Its end is not in it.
    public let isCut: Bool
}

/// What a timeline knows of a message.
enum MessageStanding { case there, deleted, notLoaded }

extension TimelineSnapshot {
    /// `atMs`: the message's time, by whoever knows it. One that may only stand above the loaded ones is not deleted.
    func standing(_ id: String, atMs: Int64?) -> MessageStanding {
        if let row = row(id) { return row.body == .removed ? .deleted : .there }
        return QuoteRules.place(Quote(id: id, atMs: atMs, words: nil), in: self) == .gone ? .deleted : .notLoaded
    }
}

extension RoomModel {
    /// The person's choice "Quote" on a row. `atMs`: the message's time, by whoever offered the choice: the row may be
    /// drawn no more. Nil: nothing was chosen, and the page or a message says why, or `MessageEdit.question` asks first.
    @discardableResult
    public func quote(_ id: String, atMs: Int64? = nil) -> ComposerModel.Choice? {
        let row = drawnRow(id)
        let atMs = row?.atMs ?? atMs
        // The field is an edit's: the choice is made once that has ended.
        guard mayQuote(id, atMs: atMs), writing.edit.yields(to: .quote(id, atMs: atMs)) else { return nil }
        let words = row?.quoteWords(showsAnyway: shownAnyway.contains(id))
        let choice = writing.composer.choose(Quote(id: id, atMs: atMs, words: words))
        switch choice {
        case .added, .there:
            writing.quoted(name(words, atMs: atMs))
            writing.asksForField()
        case .full: saysFull()
        case nil: break
        }
        return choice
    }

    /// False: it cannot be quoted, and the page or a message says why.
    func mayQuote(_ id: String, atMs: Int64?) -> Bool {
        let row = drawnRow(id)
        guard ComposerLine.ofRows(newest?.header) == .field, !saysGone(id, atMs: row?.atMs ?? atMs) else {
            return false
        }
        // As it was drawn, and as it is now. One that is not loaded any more is quoted like one from the file.
        guard row?.face(startsGroup: true, showsAnyway: shownAnyway.contains(id)).choices.quote ?? true,
            newest?.row(id).map({ QuoteRules.canQuote($0, .field) }) ?? true
        else { return false }
        // Before an open edit is thrown away for it.
        guard writing.edit.isOpen, writing.composer.isFull(for: id) else { return true }
        saysFull()
        return false
    }

    private func saysFull() { around.tell(L10n.mobile_composer_quote_limit(count: Int64(QuoteRules.most))) }

    /// What the bar of a quote is called: whose it is, else when it was sent.
    public func name(of quote: Quote) -> LocalizedText { name(quote.words, atMs: quote.atMs) }

    private func name(_ words: QuoteWords?, atMs: Int64?) -> LocalizedText {
        if let author = words?.author, !author.isEmpty { return L10n.room_composer_quoting(user: author) }
        return recent(atMs).map { L10n.mobile_room_quote_at(time: $0) } ?? L10n.room_composer_format_quote
    }

    /// What the button is called that takes the quote away.
    public func removal(of quote: Quote) -> LocalizedText {
        if let author = quote.words?.author, !author.isEmpty { return L10n.mobile_composer_remove_quote(user: author) }
        guard let time = recent(quote.atMs) else {
            return L10n.mobile_composer_remove_quote(user: L10n.room_composer_format_quote)
        }
        return L10n.mobile_composer_remove_quote(user: time)
    }

    private func recent(_ atMs: Int64?) -> String? {
        guard let atMs, let newest else { return nil }
        return setting?.rows(newest.header).recent(atMs)
    }

    /// "Copy text"; `atMs` as in `quote`. Nil: there is none to be copied.
    public func copy(_ id: String, atMs: Int64? = nil) -> MessageText? {
        let row = drawnRow(id)
        guard newest != nil, !saysGone(id, atMs: row?.atMs ?? atMs), let row, let face = drawnFace(id),
            face.choices.copy
        else { return nil }
        // The core marks only what the server has given back.
        return MessageText(
            id: id, atMs: row.atMs, author: face.author ?? "", words: face.words,
            staysHere: row.isDecrypted || !row.isSent && writing.staysHere(unsent: id), isCut: row.isTextCut)
    }

    /// "Select text…": the page of the message, in place of another one.
    public func selectText(_ id: String, atMs: Int64? = nil) {
        around.goesOn()
        if let text = copy(id, atMs: atMs) { lay(.text(text), id, atMs: text.atMs) } else { laid = nil }
    }

    /// "Copy text" or "Select text…" in the sheet of the menu, which is done only once that has gone. True: the message is
    /// only not loaded any more by then, and it is said that this was not done.
    public func saysLost(_ entry: MenuEntry, _ id: String, atMs: Int64?) -> Bool {
        let name: LocalizedText
        switch entry {
        case .copyText: name = entry.name
        case .selectText: name = L10n.mobile_room_select_text_title
        default: return false
        }
        guard let newest, drawnRow(id) == nil, newest.standing(id, atMs: atMs) == .notLoaded else { return false }
        saysNotLoaded(name)
        return true
    }

    /// The message was deleted since it was drawn, and that is said.
    public func saysGone(_ id: String, atMs: Int64?) -> Bool {
        guard isDeleted(id, atMs: atMs) else { return false }
        around.tell(L10n.mobile_refusal_message_gone)
        return true
    }

    /// Not when it may only stand above the loaded messages: a timeline that begins anew has not lost it.
    public func isDeleted(_ id: String, atMs: Int64?) -> Bool { newest?.standing(id, atMs: atMs) == .deleted }

    /// Of the message, by whoever knows it: also of one that has no row any more.
    func time(of id: String) -> Int64? {
        newest?.row(id)?.tsMs ?? drawnRow(id)?.atMs
            ?? over.flatMap { $0.message == id ? $0.atMs : nil }
    }

    private func drawnRow(_ id: String) -> RowValue? {
        guard case .message(let row)? = view.item(TimelineLines.id(ofMessage: id)) else { return nil }
        return row
    }

    /// As it is on screen, with its author.
    func drawnFace(_ id: String) -> RowFace? {
        guard let line = view.lines.last(where: { $0.id == TimelineLines.id(ofMessage: id) }) else { return nil }
        return drawnRow(id)?.face(
            startsGroup: true, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers)
    }

    /// Of bars without words, as after a new start, by the rows that are drawn.
    func nameQuotes() {
        writing.composer.look { [weak self] id in
            guard let self else { return nil }
            return drawnRow(id)?.quoteWords(showsAnyway: shownAnyway.contains(id))
        }
    }
}
