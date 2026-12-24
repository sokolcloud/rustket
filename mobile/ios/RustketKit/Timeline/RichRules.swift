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
    /// It is covered until the spoilers of the row are shown.
    let isSpoiler: Bool

    init(_ text: String, style: RunStyle = [], role: RunRole = .plain, link: URL? = nil, isSpoiler: Bool = false) {
        self.text = text
        self.style = style
        self.role = role
        self.link = link
        self.isSpoiler = isSpoiler
    }

    /// The words alone.
    fileprivate var withoutLink: RichRun { RichRun(text, style: style, isSpoiler: isSpoiler) }

    fileprivate func looksLike(_ other: RichRun) -> Bool {
        style == other.style && role == other.role && isSpoiler == other.isSpoiler && link == other.link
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

    /// Whether `words` are the place that `link` leads to, as the facade writes it: in small letters and
    /// without "www.".
    static func isPlace(_ words: String, of link: URL) -> Bool {
        let address = link.absoluteString.lowercased()
        var place = address[place(in: address)]
        if let at = place.lastIndex(of: "@") { place = place[place.index(after: at)...] }
        while place.hasPrefix("www.") { place = place.dropFirst(4) }
        guard !words.isEmpty, place.hasPrefix(words) else { return false }
        let port = place.dropFirst(words.count)
        return port.isEmpty || port.first == ":" && port.dropFirst().allSatisfy(\.isNumber)
    }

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
/// texts in order; what does not fit ends the first text that is too long and all after it.
struct TextBudget {
    /// What a block costs beside its characters.
    static let blockCost = 40

    /// In UTF-16 units, as Android counts.
    private var characters: Int
    /// Blocks, and line breaks within them: thousands fit into the characters.
    private var lines: Int
    private var runs = 1000
    /// The rest is not shown.
    private(set) var isCut = false
    /// Something before the end is not shown.
    private(set) var hasGap = false

    init(characters: Int, lines: Int) {
        self.characters = characters
        self.lines = lines
    }

    /// As many lines as there can be blocks.
    static let body = TextBudget(characters: 12_000, lines: 12_000 / blockCost)
    /// Of all attachments of a row together.
    static let attachments = TextBudget(characters: 8000, lines: 8000 / blockCost)

    mutating func openBlock() -> Bool {
        guard characters >= Self.blockCost, lines > 0 else { return end() }
        characters -= Self.blockCost
        lines -= 1
        return true
    }

    mutating func openRun() -> Bool {
        guard runs > 0 else { return end() }
        runs -= 1
        return true
    }

    /// `text`, or its beginning when it does not fit: then `isCut`. No more of it is read than fits.
    mutating func take(_ text: String) -> String {
        let scalars = text.unicodeScalars
        var end = scalars.startIndex
        var units = 0
        var breaks = 0
        var afterReturn = false
        while end != scalars.endIndex {
            let scalar = scalars[end]
            let width = UTF16.width(scalar)
            let isBreak = Self.breaksLine(scalar) && !(afterReturn && scalar == "\n")
            guard units + width <= characters, !isBreak || breaks < lines else {
                _ = self.end()
                return Self.beginning(of: scalars, to: end)
            }
            units += width
            breaks += isBreak ? 1 : 0
            afterReturn = scalar == "\r"
            scalars.formIndex(after: &end)
        }
        characters -= units
        lines -= breaks
        return text
    }

    /// Whether all of `text`, which has no line breaks, fits: nothing else of it may be shown then.
    mutating func takeWhole(_ text: String) -> Bool {
        let units = text.utf16.count
        guard units <= characters else { return end() }
        characters -= units
        return true
    }

    /// For what may not be shown, whatever would fit.
    mutating func leaveOut() { hasGap = true }

    /// Always false.
    private mutating func end() -> Bool {
        isCut = true
        characters = 0
        lines = 0
        runs = 0
        return false
    }

    /// Back to the end of a character as a person sees it. One that is itself too long is split.
    private static func beginning(of scalars: String.UnicodeScalarView, to end: String.Index) -> String {
        // The scalar after the cut decides whether a character ends before it.
        let seen = String(scalars[...end])
        let kept = String(scalars[..<end])
        let whole = String(seen.dropLast())
        return kept.unicodeScalars.count - whole.unicodeScalars.count > longestCharacter ? kept : whole
    }

    /// In scalars; the longest emoji have about ten.
    private static let longestCharacter = 32

    private static func breaksLine(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0x0A...0x0D, 0x85, 0x2028, 0x2029: return true
        default: return false
        }
    }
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

    /// `blocks` with each spoiler replaced by a bar: nothing of its text, its links or its look is left.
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
        var followsLink = false
        for span in block.spans {
            let text = span.timestampMs.flatMap(context.formats.stamp) ?? span.text
            if text.isEmpty { continue }
            var run = look(span, me: context.me, inCode: isCode)
            // Neighbours of one look are one run: the number of runs is bounded too.
            if let last = runs.last, last.looksLike(run) {
                runs[runs.count - 1].text += withoutTurns(budget.take(text))
            } else if budget.openRun() {
                run.text = withoutTurns(budget.take(text))
                if !run.text.isEmpty { runs.append(run) }
            }
            if budget.isCut {
                if followsLink || runs.last?.link != nil { unlinkLast(&runs) }
                runs.append(RichRun(ellipsis, style: isCode ? .code : []))
                break
            }
            followsLink = run.link != nil
        }
        return runs
    }

    /// Behind words that name another place the facade writes the true one. A cut in a link or in the text that
    /// follows it can take that away, so the words stay without the link.
    private static func unlinkLast(_ runs: inout [RichRun]) {
        guard let last = runs.lastIndex(where: { $0.link != nil }) else { return }
        let link = runs[last].link
        for index in runs[...last].indices.reversed() {
            guard runs[index].link == link else { return }
            runs[index] = runs[index].withoutLink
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
        return RichRun("", style: style, role: role, link: link, isSpoiler: span.spoiler)
    }

    private static func mention(_ mention: MentionRef, me: String?) -> RunRole {
        switch mention.kind {
        case .all, .here: return .mentionOfAll
        case .room: return .mention
        case .user:
            return me.map { mention.target.caseInsensitiveCompare($0) == .orderedSame } ?? false
                ? .mentionOfMe : .mention
        }
    }
}
