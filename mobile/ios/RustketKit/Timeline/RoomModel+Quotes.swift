import RustketCore

/// The text of a message, for the pasteboard or for the page on which a part of it is selected.
public struct MessageText: Equatable, Sendable, Unprinted {
    let id: String
    let atMs: Int64
    /// As the row shows it; empty when nobody is named.
    public let author: String
    public let words: String
    /// The message came encrypted: a copy goes to none of the person's other devices.
    public let staysHere: Bool
    /// Its end is not in it.
    public let isCut: Bool
}

extension RoomModel {
    /// The person's choice "Quote" on a row that is drawn. Nil: nothing was chosen, and the page or a message says why.
    @discardableResult
    public func quote(_ id: String) -> ComposerModel.Choice? {
        guard ComposerLine.of(newest?.header) == .field, let row = chosen(id) else { return nil }
        let anyway = shownAnyway.contains(id)
        // As it was drawn, and as it is now.
        guard row.face(startsGroup: true, showsAnyway: anyway).choices.quote,
            newest?.rows.first(where: { $0.id == id }).map({ QuoteRules.canQuote($0, .field) }) ?? true
        else { return nil }
        let words = row.quoteWords(showsAnyway: anyway)
        let choice = writing.composer.choose(Quote(id: id, atMs: row.atMs, words: words))
        switch choice {
        case .added, .there: writing.quoted(name(words, atMs: row.atMs))
        case .full: around.tell(L10n.mobile_composer_quote_limit(count: Int64(QuoteRules.most)))
        case nil: break
        }
        return choice
    }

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

    /// "Copy text". Nil: there is none to be copied.
    public func copy(_ id: String) -> MessageText? {
        guard let row = chosen(id), let line = view.lines.last(where: { $0.id == TimelineLines.id(ofMessage: id) })
        else { return nil }
        let face = row.face(startsGroup: true, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers)
        guard face.choices.copy else { return nil }
        return MessageText(
            id: id, atMs: row.atMs, author: face.author ?? "", words: face.words, staysHere: row.isDecrypted,
            isCut: row.isTextCut)
    }

    /// "Select text…": the page of the message, in place of another one.
    public func selectText(_ id: String) { selecting = copy(id) }

    /// The person has closed the page.
    public func endSelecting() { selecting = nil }

    /// The page stays as it was opened, whatever comes, but not longer than its message.
    func dropDeletedText() {
        if let selecting, isDeleted(selecting.id, atMs: selecting.atMs) { self.selecting = nil }
    }

    /// The row as it is drawn. Nil: the message was deleted since the menu opened, and that is said.
    private func chosen(_ id: String) -> RowValue? {
        guard newest != nil else { return nil }
        let row = drawnRow(id)
        if isDeleted(id, atMs: row?.atMs) {
            around.tell(L10n.mobile_refusal_message_gone)
            return nil
        }
        return row
    }

    /// Not when it may only stand above the loaded messages: a timeline that begins anew has not lost it.
    private func isDeleted(_ id: String, atMs: Int64?) -> Bool {
        guard let newest else { return false }
        if let row = newest.rows.first(where: { $0.id == id }) { return row.body == .removed }
        // It was drawn when it was chosen, and nothing of it is known now.
        guard let atMs else { return newest.firstPageLoaded }
        return QuoteRules.place(Quote(id: id, atMs: atMs, words: nil), in: newest) == .gone
    }

    private func drawnRow(_ id: String) -> RowValue? {
        guard case .message(let row)? = view.item(TimelineLines.id(ofMessage: id)) else { return nil }
        return row
    }

    /// Of bars without words, as after a new start, by the rows that are drawn.
    func nameQuotes() {
        writing.composer.look { [weak self] id in
            guard let self else { return nil }
            return drawnRow(id)?.quoteWords(showsAnyway: shownAnyway.contains(id))
        }
    }
}
