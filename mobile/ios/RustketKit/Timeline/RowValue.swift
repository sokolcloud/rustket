import Foundation
import RustketCore

/// The texts, dates and numbers of the rows: the app's language with the phone's region, calendar, zone and
/// 12 or 24 hours.
public struct RowFormats: Equatable, Sendable, Unprinted {
    let zone: TimeZone
    let calendar: Calendar
    private let locale: Locale
    private let timeStyle: Date.FormatStyle
    private let stampStyle: Date.FormatStyle

    public init(locale: Locale, calendar: Calendar, zone: TimeZone) {
        self.zone = zone
        self.calendar = calendar
        self.locale = locale
        timeStyle = Date.FormatStyle(
            date: .omitted, time: .shortened, locale: locale, calendar: calendar, timeZone: zone)
        stampStyle = Date.FormatStyle(
            date: .abbreviated, time: .shortened, locale: locale, calendar: calendar, timeZone: zone)
    }

    /// The time of day; nil for a moment no calendar is meant for, which a message can name.
    func time(_ ms: Int64) -> String? { Self.date(ms)?.formatted(timeStyle) }

    /// The time of day so far from UTC.
    func time(_ ms: Int64, offsetMs: Int64) -> String? {
        var style = timeStyle
        style.timeZone = .gmt
        return Self.date(ms + offsetMs)?.formatted(style)
    }

    /// With its date.
    func stamp(_ ms: Int64) -> String? { Self.date(ms)?.formatted(stampStyle) }

    func number(_ value: Double, decimals: Int) -> String {
        value.formatted(
            .number.locale(locale).precision(.fractionLength(decimals)).grouping(.never)
                .rounded(rule: .toNearestOrEven))
    }

    /// In the years 1 to 9999.
    static func date(_ ms: Int64) -> Date? {
        guard (-62_135_596_800_000...253_402_300_799_999).contains(ms) else { return nil }
        return Date(timeIntervalSince1970: Double(ms) / 1000)
    }
}

/// What the rows of one room depend on beside themselves. Another one builds all rows anew.
public struct RowContext: Equatable, Sendable, Unprinted {
    let texts: Texts
    let formats: RowFormats
    /// The reader's user name: a mention of it stands out.
    let me: String?
    /// The body above the rows says already why nothing can be read.
    private let isExplained: Bool
    /// What waits does so for the room's key.
    private let waitsForKey: Bool
    /// Whether the reader can write here now: it says why a message was not sent.
    let send: SendAvailability
    /// Only then a message can be tried again.
    let line: ComposerLine
    /// As of `ComposerLine.ofRows`.
    let rows: ComposerLine
    /// How a message goes out now.
    let sending: SendEncryption
    /// Whether the reader can react here.
    let canReact: Bool
    /// The page is a thread's: that its messages are of one is not said there.
    var isInThread = false
    /// How the account's keys stand: whether a tap on a locked message leads to the password.
    var keys = Encryption.off
    /// As of `OutLine.sealed`.
    var sealed: Set<String> = []
    /// The start of the day it is.
    private let today: Date

    /// `now` counts by its day alone.
    public init(_ header: RoomHeader, formats: RowFormats, texts: Texts, me: String?, now: Date) {
        self.texts = texts
        self.formats = formats
        self.me = me
        isExplained = header.encryption.body != nil
        waitsForKey = header.encryption.key != .establishing
        send = header.send
        (line, rows) = (ComposerLine.of(header), ComposerLine.ofRows(header))
        sending = header.encryption.sending
        canReact = header.canReact
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = formats.zone
        today = calendar.startOfDay(for: now)
    }

    public static func == (one: RowContext, other: RowContext) -> Bool {
        one.texts.language == other.texts.language && one.formats == other.formats && one.me == other.me
            && one.saysPassword == other.saysPassword && one.saysWaiting == other.saysWaiting
            && one.send == other.send
            && one.line == other.line && one.rows == other.rows && one.sending == other.sending
            && one.canReact == other.canReact && one.isInThread == other.isInThread && one.sealed == other.sealed
            && EncryptionRules.unlocks(one.keys) == EncryptionRules.unlocks(other.keys) && one.today == other.today
    }

    /// Whether a locked message says that the password opens it, and one that waits what for.
    var saysPassword: Bool { !isExplained && EncryptionRules.opens(keys) == .unlock }
    var saysWaiting: Bool { !isExplained && waitsForKey }

    /// The time of day today, else with the date.
    func recent(_ ms: Int64) -> String? {
        guard let date = RowFormats.date(ms) else { return nil }
        return Days(formats.zone).between(date, today) == 0 ? formats.time(ms) : formats.stamp(ms)
    }
}

public struct RowAuthor: Equatable, Sendable, Unprinted {
    /// For their card. Nil: there is none.
    public let id: String?
    /// Empty when the server named nobody.
    public let name: String
    public let avatarUrl: String?
    /// Until the picture is there: as in the room list, `AvatarRules`.
    public let letter: String?
    public let ground: UInt32
}

extension RowAuthor {
    init(_ author: Author) {
        id = CardRules.ofAuthor(author)
        name = SpokenRules.said(author.name) ?? author.username.flatMap(SpokenRules.said) ?? ""
        avatarUrl = author.avatarUrl
        letter = AvatarRules.letter(name)
        ground = AvatarRules.ground(name)
    }
}

/// A small mark beside the time.
public struct MessageMark: Equatable, Sendable, Unprinted {
    public enum Kind: Hashable, CaseIterable, Sendable {
        /// A key.
        case encrypted
        /// An open lock: the message did not come encrypted, in a room that is.
        case readable
        /// Its `words` are drawn.
        case edited
        /// A clock.
        case sending
    }

    public let kind: Kind
    public let words: String

    /// Whether the message is encrypted or not: the one mark that stands at the end of a text.
    var isLock: Bool { kind == .encrypted || kind == .readable }
}

public struct RowHeader: Equatable, Sendable, Unprinted {
    public let author: RowAuthor
    public let time: String
    public let marks: [MessageMark]
}

public struct CollapsedLine: Equatable, Sendable, Unprinted {
    public let text: String
    /// The button's.
    public let show: String
}

public struct RowText: Equatable, Sendable, Unprinted {
    public internal(set) var blocks: [RichBlock]
    /// At the end of the text of a row without a header, or every row of an encrypted room had a line more.
    public let mark: MessageMark?
}

/// A sentence in place of a message, in italics.
public struct RowPlaceholder: Equatable, Sendable, Unprinted {
    public enum Symbol: Hashable, CaseIterable, Sendable { case lock, warning }

    public let text: String
    /// Nil for a removed message.
    public let symbol: Symbol?
    /// The name of what a tap anywhere on the message does: it opens the page for the password. Nil: nothing.
    public var unlock: String?
}

public struct ReactionChip: Equatable, Identifiable, Sendable, Unprinted {
    /// The server's name of the reaction, by which it is set and taken back. Two can show the same emoji.
    let key: String
    /// `:code:` for one of the server's own.
    public let emoji: String
    /// It is one of the server's own.
    let isCustom: Bool
    public let count: String
    /// The reader is among them: marked by a border.
    public let isMine: Bool
    /// Drawn in place of `emoji`, for the eye alone. Nil: `emoji` is drawn.
    public var picture: EmojiLook?

    public var id: String { key }

    /// What a tap asks.
    public var change: MessageChange { .react(key: key, emoji: isCustom ? nil : emoji, on: !isMine) }

    /// For the ear.
    public var spoken: LocalizedText {
        isMine
            ? L10n.mobile_room_reaction_mine(count: count, emoji: emoji)
            : L10n.mobile_room_reaction(count: count, emoji: emoji)
    }
}

public struct RowReactions: Equatable, Sendable, Unprinted {
    public let chips: [ReactionChip]
    /// "+3": those that are not listed.
    public let more: String?
    /// A tap on a chip sets or takes back the reader's own; else it shows who reacted.
    public let canReact: Bool

    /// With these in place of the same ones.
    fileprivate func alike(_ big: Set<EmojiLook>) -> RowReactions {
        let chips = chips.map { chip in
            var chip = chip
            if let look = big.first(where: { $0.address == chip.picture?.address }) { chip.picture = look }
            return chip
        }
        return RowReactions(chips: chips, more: more, canReact: canReact)
    }
}

public struct ThreadDot: Equatable, Sendable, Unprinted {
    /// Its colours: `BadgePalette`.
    public let tone: BadgeTone
    public let words: String
}

extension ThreadDot {
    init(_ mark: ThreadMark, texts: Texts) {
        tone = RowRules.tone(mark.variant)
        switch mark.variant {
        case .mention where mark.filled: words = texts.resolve(L10n.room_timeline_rc_thread_dot_mention)
        case .groupMention where mark.filled: words = texts.resolve(L10n.room_timeline_rc_thread_dot_all)
        default: words = texts.resolve(L10n.room_timeline_rc_thread_dot_unread)
        }
    }
}

public struct ThreadLine: Equatable, Sendable, Unprinted {
    public let replies: String
    /// Nil also beside `text`.
    public private(set) var lastReply: String?
    public let unread: ThreadDot?
    /// The mark of what the person typed there and is not sent; nil: there is nothing.
    public private(set) var text: String?

    /// In the order in which they are heard.
    var words: [String] { [replies, lastReply, text, unread?.words].compactMap { $0 } }

    fileprivate func marked(_ mark: String) -> ThreadLine {
        var line = self
        (line.lastReply, line.text) = (nil, mark)
        return line
    }
}

/// What the person can do with a message that did not go out, or not yet.
public struct FailedAction: Equatable, Sendable, Unprinted {
    public enum Kind: Hashable, CaseIterable, Sendable { case retry, discard }

    public let kind: Kind
    public let name: String
    /// False: its button is grey and does nothing. It stays, or the one after it would come under a finger on its way.
    public let isOn: Bool
}

public struct FailedLine: Equatable, Sendable, Unprinted {
    /// Its symbol, and whether the line has the colour of an error.
    public enum Mark: Hashable, CaseIterable, Sendable { case notSent, maybeSent, waits }

    public let mark: Mark
    /// That it was not sent, that nobody knows it, or what it waits for.
    public let text: String
    public let reason: String?
    /// "Retry" and "Send now" are off where nobody may write, and "Send now" while the keys of the room are not there.
    public let actions: [FailedAction]
    /// Said while a retry waits.
    let waits: String
}

/// What a row is made of, each drawn below the one before it.
public enum RowPart: Equatable, Sendable, Unprinted {
    /// "Replied in a thread: …", quiet.
    case inThread(String)
    case header(RowHeader)
    /// In place of everything of the message.
    case collapsed(CollapsedLine)
    /// Centred and quiet.
    case system(String)
    /// The card of a video call, under its system line.
    case call(String)
    case text(RowText)
    case placeholder(RowPlaceholder)
    /// Quiet, in italics: something of the message is not shown.
    case note(String)
    /// In the colour of an error.
    case warning(String)
    /// Of a row without a header.
    case marks([MessageMark])
    case attachments([AttachmentNode])
    case reactions(RowReactions)
    case thread(ThreadLine)
    case failed(FailedLine)
}

/// What the menu of a row offers beside what the row itself does.
public struct RowChoices: Equatable, Sendable {
    public let quote: Bool
    /// "Copy text" and "Select text…".
    public let copy: Bool
    /// "More": the server may take a change of the message.
    public let more: Bool
    /// To be shared, each by itself.
    public var files: [FileChoice] = []

    /// There is a menu.
    public var any: Bool { quote || copy || more || !files.isEmpty }

    static let none = RowChoices(quote: false, copy: false, more: false)
}

/// What is on screen of a row, and what VoiceOver hears of it.
public struct RowFace: Equatable, Sendable, Unprinted {
    /// From top to bottom.
    public let parts: [RowPart]
    public let spoken: RowSpoken
    public let choices: RowChoices
    /// The server's own emoji whose pictures `parts` show.
    public let emoji: Set<EmojiLook>

    fileprivate init(parts: [RowPart], spoken: RowSpoken, choices: RowChoices, emoji: Set<EmojiLook>? = nil) {
        self.parts = emoji == nil ? Self.alike(parts) : parts
        self.spoken = spoken
        self.choices = choices
        self.emoji = emoji ?? Self.emoji(self.parts)
    }

    /// The same emoji alone in its message and as a reaction to it is fetched once.
    private static func alike(_ parts: [RowPart]) -> [RowPart] {
        guard let place = parts.firstIndex(where: { if case .reactions = $0 { true } else { false } }),
            case .reactions(let reactions) = parts[place]
        else { return parts }
        let big = emoji(parts).filter(\.isBig)
        guard !big.isEmpty else { return parts }
        var parts = parts
        parts[place] = .reactions(reactions.alike(big))
        return parts
    }

    private static func emoji(_ parts: [RowPart]) -> Set<EmojiLook> {
        var all: Set<EmojiLook> = []
        for part in parts {
            switch part {
            case .text(let text): all.formUnion(RichRules.emoji(text.blocks))
            case .attachments(let nodes): all.formUnion(AttachmentRules.emoji(nodes))
            case .reactions(let reactions): all.formUnion(reactions.chips.compactMap(\.picture))
            default: break
            }
        }
        return all
    }

    /// The text of the message as it is copied: the blocks as they are shown, one on a line. Nothing of attachments.
    /// The app gets it as a `MessageText`, which says where a copy may go.
    var words: String {
        parts.compactMap { part in
            switch part {
            case .text(let text): text.blocks.map(RichRules.copied).joined(separator: "\n")
            case .system(let text): text
            default: nil
            }
        }.joined(separator: "\n")
    }

    /// Its text is not there yet.
    public var isLocked: Bool {
        parts.contains { if case .placeholder(let shown) = $0 { shown.symbol == .lock } else { false } }
    }

    /// Nil: no name stands there, as in a system line.
    var author: String? {
        parts.lazy.compactMap { part -> String? in
            if case .header(let header) = part { return header.author.name } else { return nil }
        }.first
    }

    /// Of a message that did not go out, or not yet.
    public var failed: FailedLine? {
        parts.lazy.compactMap { part -> FailedLine? in
            if case .failed(let line) = part { return line } else { return nil }
        }.first
    }

    /// All pictures of its attachments. None of a row that is folded away.
    public var pictures: [PictureLook] {
        parts.flatMap { part in
            if case .attachments(let nodes) = part { return AttachmentRules.pictures(nodes) } else { return [] }
        }
    }

    /// The line of its thread has this mark, also where there would be none. `line`: that one.
    fileprivate func marked(_ mark: String, _ line: ThreadLine) -> RowFace {
        var parts = parts
        let marked: ThreadLine
        if let place = parts.firstIndex(where: { if case .thread = $0 { true } else { false } }),
            case .thread(let known) = parts[place]
        {
            marked = known.marked(mark)
            parts[place] = .thread(marked)
        } else {
            marked = line.marked(mark)
            parts.append(.thread(marked))
        }
        return RowFace(parts: parts, spoken: spoken.threaded(marked), choices: choices, emoji: emoji)
    }

    /// What is heard. `isRetrying`: a ring stands in place of the buttons, and they are no actions either.
    public func spoken(isRetrying: Bool) -> RowSpoken {
        guard isRetrying, let failed else { return spoken }
        return spoken.waiting(failed.waits)
    }
}

/// Everything a row shows and says, ready to be drawn; no facade type in it.
public struct RowValue: Equatable, Sendable, Identifiable, Unprinted {
    public let id: String
    public let revision: UInt64
    public let atMs: Int64
    /// The reader wrote it.
    public let isMine: Bool
    /// It is on its way: the avatar is dimmed, not the text.
    public let isPending: Bool
    /// The server has it, as far as the row tells.
    let isSent: Bool
    /// It came encrypted and is shown decrypted.
    let isDecrypted: Bool
    /// The end of its text is not shown.
    let isTextCut: Bool

    private let collapsed: Look?
    private let covered: Look
    /// Nil: it has no spoiler.
    private let uncovered: Look?
    /// Nil: it begins no thread here.
    private let threadMarks: ThreadMarks?

    public init(_ row: MessageRow, in context: RowContext) {
        id = row.id
        revision = row.revision
        atMs = row.tsMs
        isMine = row.author.isMe
        isPending = row.delivery == .sending
        isSent = row.delivery == .sent
        isDecrypted = row.encrypted != nil

        let builder = RowBuilding(row, context)
        collapsed = CollapseRules.collapsed(row).map { builder.collapsed($0) }
        let content = builder.content()
        isTextCut = content.isTextCut
        covered = builder.look(content.covered)
        uncovered = content.hasSpoiler ? builder.look(content) : nil
        threadMarks = builder.threadMarks
    }

    /// What to draw now. `startsGroup`: the line's; `showsAnyway`: the reader showed the collapsed row;
    /// `showsSpoilers`: and its spoilers; `hasThreadText`: the line's. Nothing is built here, and what is not shown is
    /// not in it.
    public func face(
        startsGroup: Bool, showsAnyway: Bool = false, showsSpoilers: Bool = false, hasThreadText: Bool = false
    ) -> RowFace {
        var look = covered
        if let collapsed, !showsAnyway {
            return startsGroup ? collapsed.first : collapsed.following
        } else if let uncovered, showsSpoilers {
            look = uncovered
        }
        let face = startsGroup ? look.first : look.following
        guard let threadMarks, let mark = hasThreadText ? threadMarks.withText : threadMarks.unsent else { return face }
        return face.marked(mark, threadMarks.line)
    }

    /// For the bar of a quote. Its spoilers stay covered, whatever of them is shown; `showsAnyway` as for `face`.
    func quoteWords(showsAnyway: Bool) -> QuoteWords? {
        QuoteRules.words(face(startsGroup: true, showsAnyway: showsAnyway))
    }

    static func isLocked(_ reason: EncryptedReason) -> Bool { reason == .locked || reason == .waiting }

    fileprivate struct Look: Equatable, Sendable, Unprinted {
        /// With its author.
        let first: RowFace
        /// Within a group.
        let following: RowFace
    }
}

/// The marks that the line of a row's thread can have, by the rule of the room list.
private struct ThreadMarks: Equatable, Sendable, Unprinted {
    /// As it is without a reply.
    let line: ThreadLine
    /// Of a reply that the core has and did not send; nil: there is none.
    let unsent: String?
    /// While a text waits there too.
    let withText: String?
}

/// The parts of a row that come from the message.
private struct RowContent {
    var inThread: String?
    /// Nil: `instead` stands there.
    var blocks: [RichBlock]?
    /// The parts of a body that is no text.
    var instead: [RowPart] = []
    var notes: [RowPart] = []
    var attachments: [AttachmentNode] = []
    /// Below the attachments.
    var tail: [RowPart] = []
    var isTextCut = false
    /// Of cards that are covered with the spoilers.
    var coveredLinks: Set<URL> = []

    /// Its spoilers are covered.
    private(set) var isCovered = false

    var hasSpoiler: Bool { RichRules.hasSpoiler(blocks ?? []) || AttachmentRules.hasSpoiler(attachments) }

    var covered: RowContent {
        guard hasSpoiler else { return self }
        var covered = self
        covered.isCovered = true
        covered.blocks = blocks.map(RichRules.covered)
        covered.attachments = AttachmentRules.covered(attachments, without: coveredLinks)
        return covered
    }
}

private struct RowBuilding {
    let row: MessageRow
    let context: RowContext
    let isSystem: Bool
    let header: RowHeader

    init(_ row: MessageRow, _ context: RowContext) {
        self.row = row
        self.context = context
        if case .system = row.body { isSystem = true } else { isSystem = false }
        header = RowHeader(
            author: RowAuthor(row.author), time: context.formats.time(row.tsMs) ?? "",
            marks: Self.marks(row, context.texts))
    }

    private static func marks(_ row: MessageRow, _ texts: Texts) -> [MessageMark] {
        let lock = EncryptionRules.lock(row.encrypted, openLock: row.openLock)
        let marks: [(MessageMark.Kind, LocalizedText?)] = [
            (lock?.isClosed == false ? .readable : .encrypted, lock?.words),
            (.edited, row.edited ? L10n.room_render_edited : nil),
            (.sending, row.delivery == .sending ? L10n.mobile_room_sending : nil),
        ]
        return marks.compactMap { kind, words in words.map { MessageMark(kind: kind, words: texts.resolve($0)) } }
    }

    func collapsed(_ why: Collapsed) -> RowValue.Look {
        let parts = CollapseRules.parts(why, failed: failed, texts: context.texts)
        // The marks are of the message.
        let quiet = RowHeader(author: header.author, time: header.time, marks: [])
        let spoken = RowSpoken(
            lead: RowRules.joined([quiet.author.name, quiet.time]), parts, choices: .none, author: quiet.author,
            texts: context.texts)
        return RowValue.Look(
            first: RowFace(parts: [.header(quiet)] + parts, spoken: spoken, choices: .none),
            following: RowFace(parts: parts, spoken: spoken, choices: .none))
    }

    func look(_ content: RowContent) -> RowValue.Look {
        let choices = RowChoices(
            quote: QuoteRules.canQuote(row, context.rows), copy: hasText(content), more: MenuRules.mayAct(row),
            // The name of a covered message's file is no secret, but a tap anywhere shows what is covered first.
            files: content.isCovered ? [] : FileChoice.of(content.attachments))
        if isSystem {
            // Its time is only heard.
            let spoken = RowSpoken(
                lead: "", content.instead + [.note(header.time)], choices: choices, texts: context.texts)
            let face = RowFace(parts: content.instead, spoken: spoken, choices: choices)
            return RowValue.Look(first: face, following: face)
        }
        let first = parts(content, header: header)
        let lead = RowRules.joined([header.author.name, header.time] + header.marks.map(\.words))
        let spoken = RowSpoken(lead: lead, first, choices: choices, author: header.author, texts: context.texts)
        return RowValue.Look(
            first: RowFace(parts: first, spoken: spoken, choices: choices),
            following: RowFace(parts: parts(content, header: nil), spoken: spoken, choices: choices))
    }

    /// There is a text to copy, and nothing of the message is covered: the copy would tell what.
    private func hasText(_ content: RowContent) -> Bool {
        if isSystem { return row.call == nil }
        let runs = (content.blocks ?? []).lazy.flatMap(\.runs)
        return !content.isCovered && runs.contains { !FieldRules.isBlank($0.text) }
    }

    /// Without a `header` its marks stand below the text, the key or the lock at the text's end.
    private func parts(_ content: RowContent, header: RowHeader?) -> [RowPart] {
        var parts: [RowPart] = []
        var marks = header == nil ? self.header.marks : []
        if let text = content.inThread { parts.append(.inThread(text)) }
        if let header { parts.append(.header(header)) }
        if let blocks = content.blocks, RichRules.hasContent(blocks) {
            let lock = marks.first(where: \.isLock)
            marks.removeAll(where: \.isLock)
            parts.append(.text(RowText(blocks: blocks, mark: lock)))
        }
        parts += content.instead + content.notes
        if !marks.isEmpty { parts.append(.marks(marks)) }
        if !content.attachments.isEmpty { parts.append(.attachments(content.attachments)) }
        return parts + content.tail
    }

    /// With its spoilers shown.
    func content() -> RowContent {
        let texts = context.texts
        var content = RowContent()
        var isCut = false
        var emoji = EmojiBudget()
        switch row.body {
        case .rich(let text, let textCut):
            var budget = TextBudget.body
            content.blocks = RichRules.blocks(text, in: context, budget: &budget)
            isCut = textCut || budget.isCut
            emoji = budget.emoji
        case .system(let text):
            content.instead = [.system(texts.resolve(text))]
            if row.call != nil { content.instead.append(.call(texts.resolve(L10n.videoconf_call))) }
            return content
        case .encrypted(let reason):
            content.instead = [
                .placeholder(
                    RowPlaceholder(
                        text: texts.resolve(
                            EncryptionRules.placeholder(
                                reason, saysPassword: context.saysPassword, saysWaiting: context.saysWaiting)),
                        symbol: RowValue.isLocked(reason) ? .lock : .warning,
                        unlock: EncryptionRules.opens(reason, in: context.keys)
                            .map { texts.resolve(EncryptionRules.action($0)) }))
            ]
        case .removed:
            content.instead = [
                .placeholder(RowPlaceholder(text: texts.resolve(L10n.room_render_sys_rm), symbol: nil))
            ]
        }
        if !context.isInThread {
            content.inThread = row.inThread.map {
                texts.resolve($0.isEmpty ? L10n.room_timeline_in_thread : L10n.room_timeline_in_thread_of(text: $0))
            }
        }
        let cutNote = RowPart.note(texts.resolve(L10n.room_render_text_cut))
        content.isTextCut = isCut
        if isCut { content.notes.append(cutNote) }
        if let note = EncryptionRules.lock(row.encrypted, openLock: row.openLock)?.note {
            content.notes.append(.warning(texts.resolve(note)))
        }
        var budget = TextBudget.attachments
        budget.emoji = emoji
        content.attachments = AttachmentRules.tree(row.attachments, in: context, budget: &budget)
        // Once is enough.
        if budget.isCut || budget.hasGap, !isCut { content.tail.append(cutNote) }
        content.tail += tail(&budget.emoji)
        if content.hasSpoiler { content.coveredLinks = AttachmentRules.linksBehindSpoilers(row) }
        return content
    }

    private func tail(_ emoji: inout EmojiBudget) -> [RowPart] {
        let texts = context.texts
        var parts: [RowPart] = []
        if row.moreAttachments > 0 {
            parts.append(.note(texts.resolve(L10n.room_render_attachments_hidden(count: Int64(row.moreAttachments)))))
        }
        if row.partHidden { parts.append(.note(texts.resolve(L10n.room_render_part_hidden))) }
        if !row.reactions.isEmpty || row.moreReactions > 0 {
            let chips = row.reactions.map { reaction in
                let picture = emoji.take(reaction.imageUrl) ? reaction.imageUrl : nil
                return ReactionChip(
                    key: reaction.key, emoji: reaction.emoji, isCustom: reaction.imageUrl != nil,
                    count: String(reaction.count), isMine: reaction.mine,
                    picture: picture.map { EmojiLook(address: $0) })
            }
            parts.append(
                .reactions(
                    RowReactions(
                        chips: chips,
                        more: row.moreReactions == 0
                            ? nil : texts.resolve(L10n.mobile_room_more_reactions(count: String(row.moreReactions))),
                        canReact: context.canReact)))
        }
        if let thread = row.thread, !context.isInThread { parts.append(.thread(line(thread))) }
        if let failed { parts.append(.failed(failed)) }
        return parts
    }

    var threadMarks: ThreadMarks? {
        guard !context.isInThread, !isSystem, row.tmid == nil, row.delivery == .sent else { return nil }
        let texts = context.texts
        func mark(hasDraft: Bool) -> String? {
            RowRules.typedMark(row.threadUnsent, hasDraft: hasDraft).map { texts.resolve(RowRules.markText($0)) }
        }
        return ThreadMarks(
            line: ThreadLine(
                replies: texts.resolve(L10n.room_timeline_replies(count: 0)), lastReply: nil, unread: nil),
            unsent: mark(hasDraft: false), withText: mark(hasDraft: true))
    }

    private func line(_ thread: ThreadSummary) -> ThreadLine {
        let texts = context.texts
        return ThreadLine(
            replies: texts.resolve(L10n.room_timeline_replies(count: Int64(clamping: thread.replies))),
            lastReply: thread.lastReplyMs.flatMap(context.recent).map {
                texts.resolve(L10n.room_timeline_last_reply(time: $0))
            },
            unread: thread.unread.map { ThreadDot($0, texts: texts) })
    }

    private var failed: FailedLine? {
        switch row.delivery {
        case .sent, .sending: return nil
        case .failed(let reason):
            // The server's refusal stays the reason of one of which the core has told only at a retry that it is sealed,
            // and is it again where the room is encrypted.
            let sealed = ErrorInfo(kind: .encryptionRequired, reason: nil)
            let isRefused =
                context.sealed.contains(row.id)
                && SendFailure.isSealed(sealed, send: context.send, sending: context.sending)
            let error = isRefused ? sealed : reason
            let lines = SendFailure.lines(
                error, maybeSent: row.maybeSent, send: context.send, sending: context.sending)
            // One that was written to go out encrypted does not do so here any more.
            let isSealed = SendFailure.isSealed(error, send: context.send, sending: context.sending)
            return line(
                row.maybeSent ? .maybeSent : .notSent, lines.text, lines.why,
                isSealed ? nil : L10n.room_timeline_retry)
        case .waiting(let reason):
            let lines = SendFailure.lines(
                reason, line: context.line, sending: context.sending, isLost: row.lostWithApp)
            let takesIt = SendFailure.takesNow(reason, line: context.line, sending: context.sending)
            return line(.waits, lines.text, lines.why, takesIt ? L10n.scheduled_send_now : nil)
        }
    }

    /// `again`: the words of the button that sends it now; nil: it has none.
    private func line(
        _ mark: FailedLine.Mark, _ text: LocalizedText, _ why: LocalizedText?, _ again: LocalizedText?
    ) -> FailedLine {
        let texts = context.texts
        let retry = again.map {
            FailedAction(kind: .retry, name: texts.resolve($0), isOn: context.line == .field)
        }
        let discard = FailedAction(kind: .discard, name: texts.resolve(L10n.room_timeline_discard), isOn: true)
        return FailedLine(
            mark: mark, text: texts.resolve(text), reason: why.map(texts.resolve),
            actions: [retry, discard].compactMap(\.self), waits: texts.resolve(L10n.mobile_room_sending))
    }
}
