import RustketCore

/// A message that the next one quotes.
public struct Quote: Equatable, Sendable, Identifiable, Unprinted {
    public let id: String
    /// When it was sent, in ms since 1970; nil: not known.
    public let atMs: Int64?
    /// Nil after a new start of the app, until its row is there.
    public internal(set) var words: QuoteWords?
}

/// What the bar of a quote shows. It is somebody else's: it is kept in memory only.
public struct QuoteWords: Equatable, Sendable, Unprinted {
    /// As the row shows it: empty when the server named nobody.
    public let author: String
    /// The first line of the message, else the name of its file. Nil: neither is there, or the row is collapsed.
    public let excerpt: String?
}

/// A typed text with the messages that it quotes. They change hands together. No default for either: whoever hands on
/// the one names the other.
struct Written: Equatable, Sendable, Unprinted {
    var text: String
    /// In the order in which they were chosen.
    var quotes: [Quote]
    /// A reply that the room is to show too. Not in the file.
    var alsoToRoom = false
    /// The tap was made under the closed lock: it goes out encrypted or not at all. Only another tap of the person's
    /// ends that. Not in the file.
    var onlyEncrypted = false

    static let none = Written(text: "", quotes: [])

    /// What was taken comes back in front of what was typed and chosen since.
    static func back(_ taken: Written, _ since: Written) -> Written {
        Written(
            text: ComposerText.back(taken.text, since.text), quotes: QuoteRules.back(taken.quotes, since.quotes),
            alsoToRoom: taken.alsoToRoom || since.alsoToRoom,
            onlyEncrypted: taken.onlyEncrypted || since.onlyEncrypted)
    }

    /// The same text with quotes of the same messages.
    func isSame(as other: Written) -> Bool { text == other.text && quotes.map(\.id) == other.quotes.map(\.id) }
}

/// The lists `excerpt`, `quotes` and `older` of `mobile/rules/composer.json`: Android has the same rules.
enum QuoteRules {
    /// So many messages one message quotes at most.
    static let most = 20
    /// Of an excerpt, in UTF-16 units.
    private static let longest = 80

    enum Place {
        /// The facade takes it.
        case loaded
        /// It may stand above the loaded messages.
        case older
        case gone
    }

    /// Whether the row offers "Quote" where `line` stands at the room's end. A collapsed row offers nothing, whatever
    /// this says.
    static func canQuote(_ row: MessageRow, _ line: ComposerLine) -> Bool {
        // Of one that came encrypted the server would show the others nothing.
        line == .field && isQuotable(row) && row.encrypted == nil
    }

    private static func isQuotable(_ row: MessageRow) -> Bool {
        guard case .rich = row.body else { return false }
        return row.delivery == .sent && !row.ephemeral
    }

    /// `line` without the white space at its ends, or its beginning. Nil: there is nothing else.
    static func excerpt(_ line: String) -> String? {
        let all = line.unicodeScalars
        guard let first = all.firstIndex(where: { !isSpace($0) }), let last = all.lastIndex(where: { !isSpace($0) })
        else { return nil }
        let words = all[first...last]
        var (end, units) = (words.startIndex, 0)
        while end < words.endIndex {
            units += UTF16.width(words[end])
            guard units <= longest else { return String(words[..<end]) + RichRules.ellipsis }
            end = words.index(after: end)
        }
        return String(words)
    }

    private static func isSpace(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .spaceSeparator, .lineSeparator, .paragraphSeparator: return true
        default: return scalar == "\t"
        }
    }

    /// Those of a message that came back, and behind them those chosen since. None is left out, however many they are.
    static func back(_ sent: [Quote], _ since: [Quote]) -> [Quote] {
        var ids: Set<String> = []
        return (sent + since).filter { ids.insert($0.id).inserted }
    }

    static func place(_ quote: Quote, in room: TimelineSnapshot) -> Place {
        if let row = room.row(quote.id) { return isQuotable(row) ? .loaded : .gone }
        // On a slow network it would else be called gone. So with a thread's first message: a page asks for it again.
        guard room.firstPageLoaded, !room.isMissingParent(quote.id) else { return .older }
        guard room.hasMoreBefore else { return .gone }
        guard let at = quote.atMs, let from = room.loadedFromMs else { return .older }
        return at <= from ? .older : .gone
    }

    /// Older pages can bring what is missing. Not when one is gone: the facade refuses the message anyway.
    static func needPages(_ quotes: [Quote], in room: TimelineSnapshot) -> Bool {
        let places = quotes.map { place($0, in: room) }
        return places.contains(.older) && !places.contains(.gone)
    }

    /// Of what is drawn: what is covered or collapsed there is not in them. Nil: nobody is named, as in a system line.
    static func words(_ face: RowFace) -> QuoteWords? {
        var (author, text, file): (String?, String?, String?)
        for part in face.parts {
            switch part {
            case .header(let header): author = header.author.name
            case .text(let body): text = body.blocks.lazy.compactMap(firstLine).first
            case .attachments(let nodes): file = nodes.lazy.compactMap(fileName).first
            default: break
            }
        }
        return author.map { QuoteWords(author: $0, excerpt: text ?? file) }
    }

    private static func firstLine(_ block: RichBlock) -> String? {
        block.runs.map(\.text).joined().split(whereSeparator: \.isNewline).lazy.compactMap { excerpt(String($0)) }.first
    }

    private static func fileName(_ node: AttachmentNode) -> String? {
        // Without a kind the title is the kind.
        guard case .file(let file)? = node.look, file.kind != nil else { return nil }
        return excerpt(file.title)
    }
}
