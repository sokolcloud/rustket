import Foundation
import RustketCore

/// What the colour and the ground of a run say.
public enum RunRole: Hashable, CaseIterable, Sendable {
    case plain
    /// Underlined too, so that it is never told by its colour alone.
    case link
    /// Of a person or a room.
    case mention
    case mentionOfMe
    /// `@all` and `@here`.
    case mentionOfAll
    /// Where the link before or behind it leads, in brackets: the facade's word, quiet, and never the sender's.
    case linkHost
    /// A spoiler nobody opened: colour and ground are the same.
    case covered
}

public struct RunStyle: OptionSet, Hashable, Sendable {
    public let rawValue: UInt8
    public init(rawValue: UInt8) { self.rawValue = rawValue }

    public static let bold = RunStyle(rawValue: 1)
    public static let italic = RunStyle(rawValue: 2)
    public static let strike = RunStyle(rawValue: 4)
    /// Monospaced.
    public static let code = RunStyle(rawValue: 8)
}

/// A piece of a block's text in one look. The pieces joined are the block's text.
public struct RichRun: Equatable, Sendable, Unprinted {
    public internal(set) var text: String
    public let style: RunStyle
    public let role: RunRole
    /// Where a tap leads: only an address that `LinkRules` opens.
    public let link: URL?
    /// The user name of a mention whose tap opens a card: not of the reader's own.
    public let person: String?
    /// It is covered until the spoilers of the row are shown.
    let isSpoiler: Bool
    /// The picture of one of the server's own emoji, drawn in place of `text`, which says it to everything but the
    /// eye. Nil: the words are drawn.
    public internal(set) var emoji: String?

    /// What a tap opens: `link`, or the card of `person` by `PersonLink`.
    public var tap: URL? { link ?? person.flatMap(PersonLink.to) }

    init(
        _ text: String, style: RunStyle = [], role: RunRole = .plain, link: URL? = nil, person: String? = nil,
        isSpoiler: Bool = false, emoji: String? = nil
    ) {
        self.text = text
        self.style = style
        self.role = role
        self.link = link
        self.person = person
        self.isSpoiler = isSpoiler
        self.emoji = emoji
    }

    /// What is drawn. Between letters that go from right to left a host that begins with a number, or ends in a
    /// slash, would be set in another order ("example.org.2"): it stands for itself.
    public var drawn: String {
        guard role == .linkHost else { return text }
        let words = "\u{2066}\(text.trimmingCharacters(in: .whitespaces))\u{2069}"
        return leads ? words + " " : " " + words
    }

    /// The host of the link behind it, not of the one before.
    var leads: Bool { role == .linkHost && RichRules.leads(text) }

    /// The words alone.
    fileprivate var withoutLink: RichRun {
        RichRun(text, style: style, isSpoiler: isSpoiler, emoji: emoji)
    }

    /// Two pictures never become one, nor one and the words beside it.
    fileprivate func looksLike(_ other: RichRun) -> Bool {
        emoji == nil && other.emoji == nil && style == other.style && role == other.role && isSpoiler == other.isSpoiler
            && link == other.link
            && person == other.person
    }
}

/// What a block is drawn as.
public enum RichKind: Equatable, Sendable, Unprinted {
    /// Without runs it is an empty line.
    case paragraph
    /// From 1, the largest, to 4.
    case heading(level: Int)
    case code(language: String?)
    /// `marker` stands before the text: a bullet or "3.".
    case item(marker: String, level: Int)
    /// `words`: whether it is done, for the ear.
    case task(done: Bool, words: String)
    case bigEmoji
    case rule
}

/// One text on screen, with a bar at its side for each `quoteDepth`.
public struct RichBlock: Equatable, Sendable, Unprinted {
    public let kind: RichKind
    public let quoteDepth: Int
    public internal(set) var runs: [RichRun]

    init(_ kind: RichKind, quoteDepth: Int = 0, _ runs: [RichRun] = []) {
        self.kind = kind
        self.quoteDepth = quoteDepth
        self.runs = runs
    }

    /// The picture of one of its runs; nil: its words are drawn.
    public func emoji(_ run: RichRun) -> EmojiLook? {
        run.emoji.map { EmojiLook(address: $0, isBig: kind == .bigEmoji) }
    }
}

/// A mention's way to a card, as a link of its text. It never leaves the app, and no message can hold one: of its
/// addresses only those that `LinkRules` opens become links.
public enum PersonLink {
    private static let start = "rustket-person:"

    static func to(_ username: String) -> URL? {
        username.addingPercentEncoding(withAllowedCharacters: .alphanumerics).flatMap { URL(string: start + $0) }
    }

    /// The user name; nil: it is another link.
    public static func person(_ link: URL) -> String? {
        let address = link.absoluteString
        guard address.hasPrefix(start) else { return nil }
        return String(address.dropFirst(start.count)).removingPercentEncoding
    }
}

public enum LinkRules {
    private static let schemes = ["http://", "https://", "mailto:"].map { Array($0.utf8) }

    /// Whether an address of a message opens outside the app. The facade lets only these schemes
    /// through; this is the second look.
    public static func opens(_ address: String?) -> Bool {
        guard let address, schemes.contains(where: { begins(address, with: $0) }) else { return false }
        return !address.unicodeScalars.contains(where: isSpaceOrControl)
    }

    /// Nil: it does not open, and nothing marks it as a link.
    static func link(_ address: String?) -> URL? {
        guard let address, opens(address) else { return nil }
        return URL(string: address)
    }

    /// The address itself, to be read by a person: its beginning when it is long, with the whole of its place.
    /// It is only shown. Nil: the place is too long to be shown, and its end, where the true host stands, is
    /// never cut.
    static func words(_ link: URL) -> String? {
        let address = link.absoluteString
        let place = place(in: address)
        guard address.utf16.index(place.lowerBound, offsetBy: maxPlace + 1, limitedBy: place.upperBound) == nil
        else { return nil }
        let end = max(address.prefix(maxWords).endIndex, place.upperBound)
        return end == address.endIndex ? address : address[..<end] + RichRules.ellipsis
    }

    private static let maxWords = 300
    /// In UTF-16 units: twice the longest name of a host.
    private static let maxPlace = 512

    /// As the facade gives the address of a card: without a user's name before its place.
    static func withoutUser(_ address: String) -> String {
        let place = place(in: address)
        guard address[..<place.lowerBound].hasSuffix("//"), let at = address[place].lastIndex(of: "@") else {
            return address
        }
        return String(address[..<place.lowerBound] + address[address.index(after: at)...])
    }

    /// Behind the "//" up to the first "/", "?" or "#"; in a mail address all up to the "?" or "#".
    private static func place(in address: String) -> Range<String.Index> {
        let rest = address[(address.firstIndex(of: ":").map(address.index(after:)) ?? address.startIndex)...]
        let isMail = !rest.hasPrefix("//")
        let place = isMail ? rest : rest.dropFirst(2)
        let end = place.firstIndex { $0 == "?" || $0 == "#" || $0 == "/" && !isMail }
        return place.startIndex..<(end ?? place.endIndex)
    }

    /// With something after the scheme.
    private static func begins(_ address: String, with scheme: [UInt8]) -> Bool {
        address.utf8.count > scheme.count
            && zip(address.utf8, scheme).allSatisfy { byte, wanted in
                byte == wanted || (UInt8(ascii: "A")...UInt8(ascii: "Z")).contains(byte) && byte + 32 == wanted
            }
    }

    private static func isSpaceOrControl(_ scalar: Unicode.Scalar) -> Bool {
        if scalar.isASCII { return scalar.value <= 0x20 || scalar.value == 0x7F }
        switch scalar.properties.generalCategory {
        case .spaceSeparator, .lineSeparator, .paragraphSeparator, .control: return true
        default: return false
        }
    }
}

/// What the texts of a row may still take on screen: a row of the facade can hold 512 KiB. Shared by the
/// texts in order; what does not fit ends the first text that is too long and all after it. Android's rule too:
/// `mobile/rules/row-texts.json`.
struct TextBudget {
    /// What a block costs beside its characters, what ends a line within it, and a run that is more than words.
    static let blockCost = 40
    /// What any other run costs after a block's first: the work of the layout grows with the square of their number.
    static let runCost = 8

    /// A character, in UTF-16 units, costs 1.
    private var left: Int
    /// The rest is not shown.
    private(set) var isCut = false
    /// Something before the end is not shown.
    private(set) var hasGap = false
    /// Costs nothing of the texts.
    var emoji = EmojiBudget()

    init(_ size: Int) { left = size }

    static let body = TextBudget(12_000)
    /// Of all attachments of a row together.
    static let attachments = TextBudget(8000)

    mutating func openBlock() -> Bool { spend(Self.blockCost) }

    /// `isMore`: a link, a mention, a part of a spoiler or a time.
    mutating func openRun(isMore: Bool, isFirst: Bool) -> Bool {
        spend(isMore ? Self.blockCost : isFirst ? 0 : Self.runCost)
    }

    /// `text`, or its beginning when it does not fit: then `isCut`. No more of it is read than fits.
    mutating func take(_ text: String) -> String {
        let scalars = text.unicodeScalars
        var end = scalars.startIndex
        while end != scalars.endIndex {
            let next = scalars.index(after: end)
            let cost = Self.cost(of: scalars[end], before: next == scalars.endIndex ? nil : scalars[next])
            guard spend(cost) else { return Self.beginning(of: scalars, to: end) }
            end = next
        }
        return text
    }

    /// Whether all of `text`, which has no line breaks, fits: nothing else of it may be shown then.
    mutating func takeWhole(_ text: String) -> Bool { spend(text.utf16.count) }

    /// The run that names a link's host, in whole.
    mutating func takeHost(_ text: String) -> Bool { spend(Self.runCost + text.utf16.count) }

    /// For what may not be shown, whatever would fit.
    mutating func leaveOut() { hasGap = true }

    /// False: there is not as much, and nothing is left.
    private mutating func spend(_ cost: Int) -> Bool {
        guard cost <= left else {
            isCut = true
            left = 0
            return false
        }
        left -= cost
        return true
    }

    private static func cost(of scalar: Unicode.Scalar, before next: Unicode.Scalar?) -> Int {
        switch scalar.value {
        // Together they end one line.
        case 0x0D where next == "\n": return 1
        case 0x0A...0x0D, 0x85, 0x2028, 0x2029: return blockCost
        default: return UTF16.width(scalar)
        }
    }

    /// Back to the end of a character as a person sees it. One that is itself too long is split, and so are the two
    /// that end a line together, which nobody sees.
    private static func beginning(of scalars: String.UnicodeScalarView, to end: String.Index) -> String {
        // The scalar after the cut decides whether a character ends before it.
        let seen = String(scalars[...end])
        let kept = String(scalars[..<end])
        let whole = String(seen.dropLast())
        let isLineEnd = seen.hasSuffix("\r\n")
        return isLineEnd || kept.unicodeScalars.count - whole.unicodeScalars.count > longestCharacter ? kept : whole
    }

    /// In scalars; the longest emoji have about ten.
    private static let longestCharacter = 32
}

public enum RichRules {
    static let bullet = "•"
    static let ellipsis = "…"
    /// Deeper quotes and lists are drawn as deep as this: each level takes width from the text.
    static let maxDepth = 5
    private static let maxLanguage = 40
    static let bar = "█"
    static let longestBar = 20

    /// `rich` as it is drawn with its spoilers shown, as far as `budget` allows; a text that was cut ends
    /// with "…".
    static func blocks(_ rich: RichText, in context: RowContext, budget: inout TextBudget) -> [RichBlock] {
        var blocks: [RichBlock] = []
        for block in rich.blocks {
            guard budget.openBlock() else {
                if blocks.last.map({ $0.kind == .rule }) ?? true { blocks.append(RichBlock(.paragraph)) }
                blocks[blocks.count - 1].runs.append(RichRun(ellipsis))
                break
            }
            blocks.append(
                RichBlock(
                    kind(block.kind, context.texts), quoteDepth: min(Int(block.quoteDepth), maxDepth),
                    runs(block, in: context, budget: &budget)))
            if budget.isCut { break }
        }
        return blocks
    }

    /// `blocks` with each spoiler replaced by a bar: nothing of its text, its links or its look is left. The facade has
    /// judged the links beside it in both states.
    static func covered(_ blocks: [RichBlock]) -> [RichBlock] {
        blocks.map { block in
            guard block.runs.contains(where: \.isSpoiler) else { return block }
            var runs: [RichRun] = []
            // The styled parts of one spoiler become one bar.
            var length = 0
            func closeBar() {
                guard length > 0 else { return }
                runs.append(RichRun(String(repeating: bar, count: length), role: .covered, isSpoiler: true))
                length = 0
            }
            for run in block.runs {
                if run.isSpoiler {
                    length += run.text.prefix(longestBar - length).count
                } else {
                    closeBar()
                    runs.append(run)
                }
            }
            closeBar()
            var kind = block.kind
            // The sender's word too.
            if case .code = kind { kind = .code(language: nil) }
            return RichBlock(kind, quoteDepth: block.quoteDepth, runs)
        }
    }

    static func hasSpoiler(_ blocks: [RichBlock]) -> Bool {
        blocks.contains { $0.runs.contains(where: \.isSpoiler) }
    }

    /// Those that are drawn as pictures.
    static func emoji(_ blocks: [RichBlock]) -> Set<EmojiLook> {
        var all: Set<EmojiLook> = []
        for block in blocks { for run in block.runs { if let look = block.emoji(run) { all.insert(look) } } }
        return all
    }

    /// The line, or the lines, of a block in a copied text. Android's the same.
    static func copied(_ block: RichBlock) -> String {
        let words = block.runs.map(\.text).joined()
        let line =
            switch block.kind {
            case .item(let marker, _): "\(marker) \(words)"
            case .task(let done, _): (done ? "☑ " : "☐ ") + words
            case .rule: "———"
            case .paragraph, .heading, .code, .bigEmoji: words
            }
        return String(repeating: "> ", count: block.quoteDepth) + line
    }

    /// Whether anything of it is drawn.
    static func hasContent(_ blocks: [RichBlock]) -> Bool {
        blocks.contains { !$0.runs.isEmpty || $0.kind == .rule }
    }

    private static func kind(_ kind: BlockKind, _ texts: Texts) -> RichKind {
        switch kind {
        case .paragraph: return .paragraph
        case .heading(let level): return .heading(level: min(max(Int(level), 1), 4))
        case .code(let language):
            return .code(language: language.flatMap(SpokenRules.said).map { String($0.prefix(maxLanguage)) })
        case .listItem(let ordered, let number, let level):
            return .item(marker: ordered ? "\(number ?? 1)." : bullet, level: min(Int(level), maxDepth))
        case .task(let done):
            let words = done ? L10n.mobile_room_task_done : L10n.mobile_room_task_open
            return .task(done: done, words: texts.resolve(words))
        case .bigEmoji: return .bigEmoji
        case .rule: return .rule
        }
    }

    private static func runs(_ block: TextBlock, in context: RowContext, budget: inout TextBudget) -> [RichRun] {
        var runs: [RichRun] = []
        var isCode = false
        if case .code = block.kind { isCode = true }
        let spans = block.spans
        var label: LinkLabel?
        for index in spans.indices {
            let span = spans[index]
            var run = look(span, me: context.me, inCode: isCode)
            if span.namesHost {
                if label?.hostAt == index {
                    // Paid for already. Without words of the label it stands for nothing.
                    if label?.isShown == true { runs.append(host(run, span)) }
                    label = nil
                } else if budget.takeHost(span.text) {
                    runs.append(host(run, span))
                } else {
                    break
                }
                continue
            }
            if run.link == nil {
                label = nil
            } else if index == 0 || !areOneLabel(spans[index - 1], span) {
                label = LinkLabel(from: index, of: spans)
                // Before the words, or long ones would leave it no room.
                if let host = label?.hostAt { _ = budget.takeHost(spans[host].text) }
            }
            let isMore = run.role != .plain || run.isSpoiler || span.timestampMs != nil
            guard budget.openRun(isMore: isMore, isFirst: index == 0) else { break }
            run.text = budget.take(span.text)
            // The phone's own words for a time are not counted, and stand only for the whole of it.
            if !budget.isCut, let stamp = span.timestampMs.flatMap(context.formats.stamp) { run.text = stamp }
            run.text = withoutTurns(run.text)
            if !run.text.isEmpty {
                label?.isShown = true
                // Nothing of one that is cut, and code is read as it was written.
                if !budget.isCut, !run.style.contains(.code), let address = span.emoji?.imageUrl,
                    budget.emoji.take(address)
                {
                    run.emoji = address
                }
                if let last = runs.last, last.looksLike(run) {
                    runs[runs.count - 1].text += run.text
                } else {
                    runs.append(run)
                }
            }
            if budget.isCut { break }
        }
        guard budget.isCut else { return runs }
        if let label, label.isShown, let at = label.hostAt {
            runs.append(host(look(spans[at], me: nil, inCode: isCode), spans[at]))
        }
        for at in linksOfLastWord(runs).joined() { runs[at] = runs[at].withoutLink }
        runs.append(RichRun(ellipsis, style: isCode ? .code : []))
        return runs
    }

    private static func host(_ look: RichRun, _ span: TextSpan) -> RichRun {
        RichRun(withoutTurns(span.text), style: look.style, role: .linkHost, isSpoiler: look.isSpoiler)
    }

    /// Whether a run that names a host is that of the link behind it: the facade ends it with a space then.
    static func leads(_ host: String) -> Bool { host.first != " " }

    /// The words of a link end where a spoiler begins or ends: each part has a host of its own, on its side.
    private static func areOneLabel(_ one: TextSpan, _ next: TextSpan) -> Bool {
        one.link == next.link && one.spoiler == next.spoiler
    }

    /// The words of one link: the spans next to each other with its address.
    private struct LinkLabel {
        /// The span right behind them that names their host.
        let hostAt: Int?
        /// Something of them is drawn.
        var isShown = false

        init?(from start: Int, of spans: [TextSpan]) {
            guard spans[start].link != nil else { return nil }
            let end = spans[start...].firstIndex { !areOneLabel(spans[start], $0) }
            hostAt = end.flatMap { spans[$0].namesHost && !RichRules.leads(spans[$0].text) ? $0 : nil }
        }
    }

    /// The links that have a part in the last word of `runs` and no host beside them. The facade has judged each word
    /// in whole when it named no host.
    private static func linksOfLastWord(_ runs: [RichRun]) -> [Range<Int>] {
        var links: [Range<Int>] = []
        var index = runs.startIndex
        while index < runs.endIndex {
            let start = index
            index += 1
            // It stands beside the words and parts none.
            if runs[start].role == .linkHost { continue }
            var link: Range<Int>?
            if let address = runs[start].link {
                while index < runs.endIndex, runs[index].link == address,
                    runs[index].isSpoiler == runs[start].isSpoiler
                { index += 1 }
                let hasHost =
                    start > runs.startIndex && runs[start - 1].leads
                    || index < runs.endIndex && runs[index].role == .linkHost && !runs[index].leads
                link = hasHost ? nil : start..<index
            }
            for run in runs[start..<index] {
                let parts = run.text.unicodeScalars.split(omittingEmptySubsequences: false, whereSeparator: partsWords)
                for (number, part) in parts.enumerated() {
                    if number > 0 { links = [] }
                    if let link, !part.isEmpty { links.append(link) }
                }
            }
        }
        return links
    }

    /// White space, but for what the facade takes as too narrow to part two words (`readable_pieces` of the core).
    static func partsWords(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0x2006, 0x2008...0x200A, 0x202F, 0x205F: return false
        default: return scalar.properties.isWhitespace
        }
    }

    /// `text` without the characters that turn round how what follows them is read: they could make a link
    /// beside them read as another address. The facade takes them out of names, titles and the words of links.
    private static func withoutTurns(_ text: String) -> String {
        guard text.unicodeScalars.contains(where: turns) else { return text }
        return String(String.UnicodeScalarView(text.unicodeScalars.filter { !turns($0) }))
    }

    private static func turns(_ scalar: Unicode.Scalar) -> Bool {
        (0x202A...0x202E).contains(scalar.value) || (0x2066...0x2069).contains(scalar.value)
    }

    /// How `span` looks, without its text.
    private static func look(_ span: TextSpan, me: String?, inCode: Bool) -> RichRun {
        var style: RunStyle = []
        if span.bold || span.mention != nil { style.insert(.bold) }
        if span.italic { style.insert(.italic) }
        if span.strike { style.insert(.strike) }
        if span.code || inCode { style.insert(.code) }
        let link = LinkRules.link(span.link)
        let role = link != nil ? .link : span.mention.map { mention($0, me: me) } ?? .plain
        let person = link == nil ? span.mention.flatMap { CardRules.ofMention($0, me: me) } : nil
        return RichRun("", style: style, role: role, link: link, person: person, isSpoiler: span.spoiler)
    }

    private static func mention(_ mention: MentionRef, me: String?) -> RunRole {
        switch mention.kind {
        case .all, .here: return .mentionOfAll
        case .room: return .mention
        case .user:
            return CardRules.isMe(mention.target, me) ? .mentionOfMe : .mention
        }
    }
}
