import Foundation
import RustketCore

/// Something VoiceOver offers on a row.
public struct RowAction: Equatable, Sendable, Unprinted {
    public enum Kind: Equatable, Sendable, Unprinted {
        case open(URL)
        /// Goes to the message of this id, which the row quotes.
        case goToQuoted(String)
        /// Shows a collapsed row.
        case show
        /// Shows the row's spoilers.
        case uncover
        /// Opens the page for the encryption password.
        case unlock
        /// Opens its thread, at this message when it is a reply: `AppModel.openThread(of:in:)`.
        case openThread
        /// Of a message that did not go out.
        case failed(FailedAction.Kind)
        /// Opens a picture of the message itself, by the number of its attachment.
        case openPicture(Int)
        /// What a tap on the line of a file does, by the same number. Its name is that of a file that is not loaded:
        /// `RowAction.now`.
        case openFile(FileChoice)
        case shareFile(Int)
        /// Asks once more for its pictures that failed.
        case loadPictures
        /// Quotes the message in the next one.
        case quote
        /// Copies its text.
        case copy
        /// Shows its text on a page, where a part of it can be selected.
        case selectText
        /// Shows all that can be done with it.
        case more
        /// Opens the card of its author, of this id.
        case author(String)
        /// Opens the card of somebody whom it mentions, by the user name.
        case person(String)
    }

    public let name: String
    public let kind: Kind

    /// With the name that it has while its file stands so.
    public func now(
        _ state: DownloadState, _ sound: SoundModel.Phase?, isPreparing: Bool = false, in texts: Texts
    ) -> RowAction {
        guard case .openFile(let choice) = kind else { return self }
        let verb = FileWords.tap(choice.file.kind, state, sound, isPreparing: isPreparing)
        return RowAction(name: choice.named(verb, in: texts), kind: kind)
    }

    /// Before anything is known of the file.
    fileprivate static func open(_ file: FileChoice, in texts: Texts) -> RowAction {
        RowAction(name: file.named(FileWords.tap(file.file.kind, .idle, nil), in: texts), kind: .openFile(file))
    }
}

/// What VoiceOver hears of a row, which is one element. Its label takes the links away as elements of their
/// own, so the actions are the only way to them. So it is with the quotes that lead to their message.
public struct RowSpoken: Equatable, Sendable, Unprinted {
    private let lines: [String]
    /// Of them the one of its thread.
    private let threadAt: Int?
    public let actions: [RowAction]

    public var label: String { lines.joined(separator: "\n") }

    /// What a double tap on the row does: it shows what is collapsed or covered, or leads to the password. Nil: nothing.
    public var shows: RowAction.Kind? { actions.last { [.show, .uncover, .unlock].contains($0.kind) }?.kind }

    /// The most links, quotes and mentions that become actions.
    static let maxLinks = 50
    private static let maxName = 100

    /// Made of what is drawn and of nothing else, so it cannot tell what is covered. `lead` comes first:
    /// who and when, which a row within a group does not show.
    /// `author`: whose card it offers.
    init(lead: String, _ parts: [RowPart], choices: RowChoices, author: RowAuthor? = nil, texts: Texts) {
        var words = Words(texts: texts, choices: choices, author: author)
        words.add(lead)
        for part in parts { words.add(part) }
        (lines, threadAt, actions) = (words.lines, words.threadAt, words.actions)
    }

    private init(_ lines: [String], threadAt: Int?, actions: [RowAction]) {
        (self.lines, self.threadAt, self.actions) = (lines, threadAt, actions)
    }

    /// While a retry waits for its turn.
    func waiting(_ words: String) -> RowSpoken {
        let rest = actions.filter { if case .failed = $0.kind { false } else { true } }
        return RowSpoken(lines + [words], threadAt: threadAt, actions: rest)
    }

    /// With this line of its thread, and the way there.
    func threaded(_ line: ThreadLine) -> RowSpoken {
        let words = RowRules.joined(line.words)
        guard let threadAt, lines.indices.contains(threadAt) else {
            let open = RowAction(name: line.replies, kind: .openThread)
            return RowSpoken(lines + [words], threadAt: lines.count, actions: actions + [open])
        }
        var lines = lines
        lines[threadAt] = words
        return RowSpoken(lines, threadAt: threadAt, actions: actions)
    }

    /// With what has become of the row's pictures, at its end. `looks`: these pictures; one that failed is not opened.
    /// `files`: those of the row; one that is no picture is opened as any other file.
    public func with(
        _ pictures: [PictureShown], of looks: [PictureLook] = [], files: [FileChoice] = [], _ texts: Texts
    ) -> RowSpoken {
        let taps = zip(looks, pictures).map { ($0.number, PictureTap.on($1, hasOriginal: $0.original != nil)) }
        let closed = Dictionary(taps.filter { $0.1 != .viewer }, uniquingKeysWith: { first, _ in first })
        var lines = lines
        var actions = actions.compactMap { action -> RowAction? in
            guard case .openPicture(let number) = action.kind, let tap = closed[number] else { return action }
            return tap == .file ? files.first { $0.number == number }.map { .open($0, in: texts) } : nil
        }
        if pictures.contains(.file) { lines.append(texts.resolve(L10n.mobile_viewer_not_a_picture)) }
        if pictures.contains(.failed) {
            lines.append(texts.resolve(L10n.mobile_room_image_failed))
            let retry = texts.resolve(L10n.room_timeline_retry)
            // A message that was not sent has one of its own.
            let isTaken = actions.contains { $0.name == retry }
            let name = isTaken ? "\(retry) (\(texts.resolve(L10n.preview_image)))" : retry
            let decided = actions.prefix { if case .failed = $0.kind { true } else { false } }.count
            actions.insert(RowAction(name: name, kind: .loadPictures), at: decided)
        }
        return RowSpoken(lines, threadAt: threadAt, actions: actions)
    }

    /// A link, a quote or a mention before its name is settled.
    private struct Way: Equatable {
        let kind: RowAction.Kind
        let name: String
        /// With more in it, for two that have the same name.
        var longer: String?

        var isQuote: Bool { if case .goToQuoted = kind { true } else { false } }

        /// No two names are the same.
        static func named(_ ways: [Way]) -> [RowAction] {
            let same = Dictionary(grouping: ways, by: \.name)
            var taken: Set<String> = []
            return ways.map { way in
                let isShared = same[way.name].map { $0.count > 1 } ?? false
                let name = isShared ? way.longer ?? way.name : way.name
                var (free, number) = (name, 1)
                while !taken.insert(free).inserted {
                    number += 1
                    free = "\(name) \(number)"
                }
                return RowAction(name: free, kind: way.kind)
            }
        }
    }

    private struct Words {
        let texts: Texts
        let choices: RowChoices
        let author: RowAuthor?
        private(set) var lines: [String] = []
        private(set) var threadAt: Int?
        private var links: [Way] = []
        /// A picture in a quote is reached with the quoted message.
        private var pictures: [(number: Int, name: String)] = []
        private var isInQuote = false
        private var shows: String?
        private var unlock: String?
        private var isCovered = false
        private var failed: [FailedAction] = []
        private var thread: String?

        init(texts: Texts, choices: RowChoices, author: RowAuthor?) {
            (self.texts, self.choices, self.author) = (texts, choices, author)
        }

        var actions: [RowAction] {
            // While something is covered a tap anywhere shows it, on a quote too.
            let ways = Way.named(links.filter { !isCovered || !$0.isQuote })
            // First what the person has to decide.
            return failed.map { RowAction(name: $0.name, kind: .failed($0.kind)) }
                + (unlock.map { [RowAction(name: $0, kind: .unlock)] } ?? []) + opened + files + chosen + ways
                + (thread.map { [RowAction(name: $0, kind: .openThread)] } ?? [])
                + (shows.map { [RowAction(name: $0, kind: .show)] } ?? [])
                + (isCovered ? [RowAction(name: spoiler, kind: .uncover)] : []) + card
        }

        private var opened: [RowAction] {
            guard !isCovered else { return [] }
            let open = texts.resolve(L10n.mobile_files_open_picture)
            return Way.named(
                pictures.map { picture in
                    let name = pictures.count == 1 ? open : "\(open) (\(shortened(picture.name) ?? picture.name))"
                    return Way(kind: .openPicture(picture.number), name: name)
                })
        }

        private var files: [RowAction] {
            choices.files.filter { !$0.isDrawn }.map { .open($0, in: texts) }
        }

        private var chosen: [RowAction] {
            let shares = choices.files.map { RowAction(name: texts.resolve($0.share), kind: .shareFile($0.number)) }
            let all: [(RowAction.Kind, LocalizedText, Bool)] = [
                (.quote, L10n.room_timeline_act_quote, choices.quote),
                (.copy, L10n.room_timeline_act_copy_text, choices.copy),
                (.selectText, L10n.mobile_room_select_text, choices.copy),
            ]
            let more = RowAction(name: texts.resolve(L10n.room_timeline_more), kind: .more)
            return all.filter(\.2).map { RowAction(name: texts.resolve($0.1), kind: $0.0) } + shares
                + (choices.more ? [more] : [])
        }

        private var card: [RowAction] {
            guard let author, let id = author.id else { return [] }
            let what = texts.resolve(L10n.room_panel_user_info)
            let name = SpokenRules.said(author.name).map { SpokenRules.about(shortened($0) ?? $0, what) }
            return [RowAction(name: name ?? what, kind: .author(id))]
        }

        private var spoiler: String { texts.resolve(L10n.mobile_room_spoiler) }

        mutating func add(_ line: String?) {
            if let line = line.flatMap(SpokenRules.said) { lines.append(line) }
        }

        private mutating func add(_ parts: [String?]) { add(RowRules.joined(parts.compactMap { $0 })) }

        mutating func add(_ part: RowPart) {
            switch part {
            // Said by the lead.
            case .header, .marks: break
            case .inThread(let text):
                add(text)
                thread = text
            case .system(let text), .call(let text), .note(let text), .warning(let text): add(text)
            case .collapsed(let line):
                add(line.text)
                shows = line.show
            case .text(let text): add(text.blocks)
            case .placeholder(let placeholder):
                add(placeholder.text)
                unlock = placeholder.unlock
            case .attachments(let nodes): for node in nodes { add(node) }
            case .reactions(let reactions): add(reactions.chips.map(reaction) + [reactions.more])
            case .thread(let line):
                threadAt = lines.count
                add(line.words)
                thread = line.replies
            case .failed(let line):
                add([line.text, line.reason])
                failed = line.actions.filter(\.isOn)
            }
        }

        private func reaction(_ chip: ReactionChip) -> String {
            texts.resolve(chip.spoken)
        }

        private mutating func add(_ node: AttachmentNode) {
            switch node.look {
            case .file(let file)?:
                add([file.lock, file.kind, file.spokenTitle, file.size])
                if let picture = file.picture, picture.original != nil, !isInQuote, pictures.count < maxLinks {
                    pictures.append((picture.number, file.spokenTitle))
                }
                add(file.caption)
            case .quote(let quote)?:
                add(quote)
                add(quote.text)
            case .card(let card)?:
                // The address is long: only the action says it.
                add([card.title, card.linkHost, card.source, card.site])
                if let link = card.link { add(link: link, card.title ?? "", place: card.address.map { "(\($0))" }) }
                add(card.text)
            case .removed(let text)?: add(text)
            case nil: break
            }
            let wasInQuote = isInQuote
            if case .quote? = node.look { isInQuote = true }
            for child in node.children { add(child) }
            isInQuote = wasInQuote
        }

        private mutating func add(_ quote: QuoteLook) {
            if let author = quote.author {
                add([texts.resolve(L10n.room_composer_quoting(user: author)), quote.linkHost, quote.time])
            } else {
                let title = quote.time.map { L10n.mobile_room_quote_at(time: $0) } ?? L10n.room_composer_format_quote
                add([texts.resolve(title), quote.linkHost])
            }
            guard let id = quote.messageId else { return }
            let jump = texts.resolve(L10n.room_render_jump_to_message)
            let author = quote.author.map { shortened($0) ?? $0 }
            offer(
                Way(
                    kind: .goToQuoted(id), name: (author ?? quote.time).map { "\(jump) (\($0))" } ?? jump,
                    longer: author.flatMap { author in quote.time.map { "\(jump) (\(author), \($0))" } }))
        }

        private mutating func add(_ blocks: [RichBlock]) {
            var depth = 0
            for block in blocks {
                var line = ""
                for run in block.runs {
                    if run.role == .covered { isCovered = true }
                    line += run.role == .covered ? " \(spoiler) " : run.text
                }
                addLinks(block.runs)
                let quote = block.quoteDepth > depth ? texts.resolve(L10n.room_composer_format_quote) : nil
                depth = block.quoteDepth
                switch block.kind {
                case .code(let language): add([quote, language, line])
                // A bullet says nothing, a number does.
                case .item(let marker, _) where marker != RichRules.bullet: add([quote, "\(marker) \(line)"])
                case .task(_, let words): add([quote, words, line])
                case .paragraph, .heading, .item, .bigEmoji, .rule: add([quote, line])
                }
            }
        }

        private mutating func addLinks(_ runs: [RichRun]) {
            var index = runs.startIndex
            while index < runs.endIndex, links.count < maxLinks {
                let start = index
                index += 1
                if let person = runs[start].person { add(person: person) }
                guard let link = runs[start].link else { continue }
                // The styled parts of one link.
                while index < runs.endIndex, runs[index].link == link { index += 1 }
                add(
                    link: link, runs[start..<index].map(\.text).joined(),
                    place: host(runs[index...].first, leads: false) ?? host(runs[..<start].last, leads: true))
            }
        }

        /// What the facade names right beside a link, "(example.org)".
        private func host(_ beside: RichRun?, leads: Bool) -> String? {
            guard let beside, beside.role == .linkHost, beside.leads == leads else { return nil }
            return beside.text.trimmingCharacters(in: .whitespaces)
        }

        /// By the user name: the words beside it can be anybody's.
        private mutating func add(person: String) {
            let name = "@" + person
            let what = texts.resolve(L10n.room_panel_user_info)
            offer(Way(kind: .person(person), name: SpokenRules.about(shortened(name) ?? name, what)))
        }

        private mutating func add(link: URL, _ words: String, place: String?) {
            guard links.count < maxLinks else { return }
            let address = LinkRules.words(link)
            // Without words of its own, and with a place that is too long to be said.
            guard var name = SpokenRules.said(words) ?? address else { return }
            var place = place
            if name != address, name.count > maxName {
                if link.absoluteString.hasPrefix(name) {
                    // The address as its own words keeps its place.
                    guard let address else { return }
                    name = address
                } else if let start = beginning(of: name) {
                    name = start + RichRules.ellipsis
                } else {
                    // A part of a word can read as another place: the address is said behind it, as a card's.
                    if place == nil {
                        guard let address else { return }
                        place = "(\(address))"
                    }
                    name = name.prefix(maxName) + RichRules.ellipsis
                }
            }
            if let place { name += " " + place }
            // The words are anybody's and could sound like another action.
            offer(Way(kind: .open(link), name: texts.resolve(L10n.mobile_room_link_action(text: name))))
        }

        /// The whole words of its first letters. Nil: they are one word.
        private func beginning(of name: String) -> String? {
            let scalars = name.unicodeScalars
            let last = name.index(name.startIndex, offsetBy: maxName)
            guard let end = scalars[...last].lastIndex(where: RichRules.partsWords) else { return nil }
            return SpokenRules.said(String(scalars[..<end]))
        }

        /// Nil: it is short enough.
        private func shortened(_ name: String) -> String? {
            let short = name.prefix(maxName)
            return short.endIndex == name.endIndex ? nil : short + RichRules.ellipsis
        }

        private mutating func offer(_ way: Way) {
            if links.count < maxLinks, !links.contains(way) { links.append(way) }
        }
    }
}
