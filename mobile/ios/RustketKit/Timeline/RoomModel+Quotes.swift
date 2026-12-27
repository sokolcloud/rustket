import RustketCore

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
        guard let atMs, let newest, let time = setting?.rows(newest.header).recent(atMs) else {
            return L10n.room_composer_format_quote
        }
        return L10n.mobile_room_quote_at(time: time)
    }

    /// The text of a message for the pasteboard, or for a page of its own. Nil: there is none to be copied.
    public func copy(_ id: String) -> String? {
        guard let row = chosen(id), let line = view.lines.last(where: { $0.id == TimelineLines.id(ofMessage: id) })
        else { return nil }
        let face = row.face(startsGroup: true, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers)
        return face.choices.copy ? face.words : nil
    }

    /// The row as it is drawn. Nil: the message was deleted since the menu opened, and that is said.
    private func chosen(_ id: String) -> RowValue? {
        guard let newest else { return nil }
        let now = newest.rows.first { $0.id == id }
        // A timeline that begins anew has not lost it.
        if now.map({ $0.body == .removed }) ?? newest.firstPageLoaded {
            around.tell(L10n.mobile_refusal_message_gone)
            return nil
        }
        return drawnRow(id)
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
