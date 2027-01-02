import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The facade's records of a message, with what a test cares about; every word is invented.
enum RowRecords {
    static let server = "https://chat.example.com"
    /// 2026-12-21T10:30:00Z
    static let at: Int64 = 1_797_849_000_000
    static let day: Int64 = 86_400_000

    static func formats(_ locale: String = "en_GB", zone: TimeZone = .gmt) -> RowFormats {
        RowFormats(locale: Locale(identifier: locale), calendar: Calendar(identifier: .gregorian), zone: zone)
    }

    static func header(
        body: EncryptedBody? = nil, send: SendAvailability = .allowed, encrypted: Bool = false,
        canReact: Bool = true, key: RoomKeyState = .off, sending: SendEncryption? = nil
    ) -> RoomHeader {
        let sending = sending ?? (encrypted && send == .allowed ? .encrypted : .off)
        return RoomHeader(
            name: "general", kind: .channel, avatarUrl: "", topic: nil, send: send, canReact: canReact, dmStatus: nil,
            threads: true, threadsUnread: nil, unreadThreads: [], upload: .allowed, uploadMaxBytes: nil, join: nil,
            detailsDigest: 0,
            encryption: RoomEncryption(
                encrypted: encrypted || body != nil, key: key, body: body, sending: sending))
    }

    static func context(
        me: String? = "maya", body: EncryptedBody? = nil, formats: RowFormats = formats(), texts: Texts = .english,
        now: Int64 = at, send: SendAvailability = .allowed, encrypted: Bool = false,
        canReact: Bool = true, key: RoomKeyState = .off, account: Encryption = .ready, sending: SendEncryption? = nil
    ) -> RowContext {
        var context = RowContext(
            header(body: body, send: send, encrypted: encrypted, canReact: canReact, key: key, sending: sending),
            formats: formats, texts: texts, me: me, now: Date(timeIntervalSince1970: Double(now) / 1000))
        context.keys = account
        return context
    }

    static func author(_ name: String = "Bob", username: String? = "bob", isMe: Bool = false) -> Author {
        Author(userId: "u-bob", username: username, name: name, avatarUrl: "\(server)/avatar/bob", isMe: isMe)
    }

    static func row(
        _ body: MessageBody = plain("hello"), author: Author = author(), atMs: Int64 = at, edited: Bool = false,
        thread: ThreadSummary? = nil, inThread: String? = nil, attachments: [Attachment] = [],
        moreAttachments: UInt32 = 0, partHidden: Bool = false, reactions: [ReactionStub] = [],
        moreReactions: UInt32 = 0, delivery: Delivery = .sent, encrypted: EncryptedMark? = nil,
        collapsed: Collapsed? = nil, call: VideoCallCard? = nil, maybeSent: Bool = false,
        openLock: Bool = false, ephemeral: Bool = false, lostWithApp: Bool = false
    ) -> MessageRow {
        MessageRow(
            id: "m", revision: 7, tsMs: atMs, author: author, body: body, edited: edited, thread: thread, tmid: nil,
            inThread: inThread, attachments: attachments, moreAttachments: moreAttachments, partHidden: partHidden,
            reactions: reactions, moreReactions: moreReactions, delivery: delivery, ephemeral: ephemeral,
            encrypted: encrypted, collapsed: collapsed, call: call, maybeSent: maybeSent, openLock: openLock,
            lostWithApp: lostWithApp)
    }

    static func plain(_ text: String) -> MessageBody { rich(block(.paragraph, span(text))) }

    static func rich(_ blocks: TextBlock..., cut: Bool = false) -> MessageBody {
        .rich(text: RichText(blocks: blocks), textCut: cut)
    }

    static func text(_ text: String) -> RichText { RichText(blocks: [block(.paragraph, span(text))]) }

    static func block(_ kind: BlockKind, quote: UInt8 = 0, _ spans: TextSpan...) -> TextBlock {
        TextBlock(kind: kind, quoteDepth: quote, spans: spans)
    }

    static func span(
        _ text: String, bold: Bool = false, italic: Bool = false, strike: Bool = false, code: Bool = false,
        spoiler: Bool = false, link: String? = nil, mention: MentionRef? = nil, timestampMs: Int64? = nil,
        namesHost: Bool = false
    ) -> TextSpan {
        TextSpan(
            text: text, bold: bold, italic: italic, strike: strike, code: code, spoiler: spoiler, link: link,
            mention: mention, emoji: nil, timestampMs: timestampMs, namesHost: namesHost)
    }

    /// One of the server's own emoji.
    static func own(
        _ code: String = "tea", url: String? = nil, bold: Bool = false, strike: Bool = false,
        code isCode: Bool = false, spoiler: Bool = false, link: String? = nil
    ) -> TextSpan {
        TextSpan(
            text: ":\(code):", bold: bold, italic: false, strike: strike, code: isCode, spoiler: spoiler, link: link,
            mention: nil, emoji: EmojiRef(shortcode: code, unicode: nil, imageUrl: url ?? "/e/\(code)"),
            timestampMs: nil, namesHost: false)
    }

    /// "docs (example.org)", as the facade marks where a link leads.
    static func host(_ text: String, spoiler: Bool = false) -> TextSpan {
        span(text, spoiler: spoiler, namesHost: true)
    }

    // MARK: Attachments

    static func image(
        name: String? = "cat.png", size: UInt64? = 123_456, caption: RichText? = nil, depth: UInt8 = 0,
        encrypted: Bool = false, url: String = "\(server)/file-upload/1t/cat.png",
        fullUrl: String = "\(server)/file-upload/1/cat.png", width: UInt32? = 480, height: UInt32? = 360,
        mime: String? = "image/png"
    ) -> Attachment {
        Attachment(
            depth: depth,
            content: .image(
                url: url, fullUrl: fullUrl, width: width, height: height, mime: mime, size: size, name: name,
                caption: caption),
            encrypted: encrypted)
    }

    static func file(
        name: String? = "report.pdf", media: FileMedia = .other, size: UInt64? = 2_500_000, caption: RichText? = nil,
        depth: UInt8 = 0, url: String = "\(server)/file-upload/2/x"
    ) -> Attachment {
        Attachment(
            depth: depth,
            content: .file(
                url: url, name: name, mime: nil, size: size, media: media, caption: caption))
    }

    static func quote(
        author: String = "Priya", text: String? = "quoted", id: String? = "q1", depth: UInt8 = 0, atMs: Int64? = at,
        host: String? = nil
    ) -> Attachment {
        Attachment(
            depth: depth,
            content: .quote(
                author: author, avatarUrl: nil, tsMs: atMs, text: text.map { RowRecords.text($0) }, messageId: id,
                linkHost: host))
    }

    static func card(
        title: String? = nil, link: String? = nil, author: String? = nil, text: String? = nil, depth: UInt8 = 0,
        host: String? = nil
    ) -> Attachment {
        Attachment(
            depth: depth,
            content: .card(
                title: title, link: link, author: author, text: text.map { RowRecords.text($0) }, linkHost: host))
    }

    static func preview(
        url: String = "https://example.org/a", title: String? = "A page", description: String? = "About it",
        site: String? = "Example"
    ) -> Attachment {
        Attachment(depth: 0, content: .linkPreview(url: url, title: title, description: description, site: site))
    }

    static func removed(depth: UInt8 = 0) -> Attachment { Attachment(depth: depth, content: .removed) }

    static func reaction(
        _ emoji: String, count: UInt32 = 1, mine: Bool = false, key: String = ":x:", imageUrl: String? = nil
    ) -> ReactionStub {
        ReactionStub(key: key, emoji: emoji, imageUrl: imageUrl, count: count, mine: mine)
    }
}

extension RowFace {
    var names: [String] { parts.map(\.name) }
    var text: [RichBlock] {
        parts.lazy.compactMap { if case .text(let text) = $0 { return text.blocks } else { return nil } }.first ?? []
    }
    var attachments: [AttachmentNode] {
        parts.lazy.compactMap { if case .attachments(let nodes) = $0 { return nodes } else { return nil } }.first ?? []
    }
    var notes: [String] { parts.compactMap { if case .note(let text) = $0 { return text } else { return nil } } }
}

extension RowPart {
    var name: String {
        switch self {
        case .inThread: return "inThread"
        case .header: return "header"
        case .collapsed: return "collapsed"
        case .system: return "system"
        case .call: return "call"
        case .text: return "text"
        case .placeholder: return "placeholder"
        case .note: return "note"
        case .warning: return "warning"
        case .marks: return "marks"
        case .attachments: return "attachments"
        case .reactions: return "reactions"
        case .thread: return "thread"
        case .failed: return "failed"
        }
    }
}

extension TextBlock {
    func with(_ spans: [TextSpan]) -> TextBlock { TextBlock(kind: kind, quoteDepth: quoteDepth, spans: spans) }
}

extension AttachmentNode {
    var file: FileLook? { if case .file(let file)? = look { return file } else { return nil } }
    var quote: QuoteLook? { if case .quote(let quote)? = look { return quote } else { return nil } }
    var card: CardLook? { if case .card(let card)? = look { return card } else { return nil } }
}

extension [RichBlock] {
    /// The runs joined, a line for each block.
    var plain: String { map { $0.runs.map(\.text).joined() }.joined(separator: "\n") }
}

/// Every string a value holds, however deep: what a view or a dump of its memory could show.
func strings(in value: Any) -> [String] {
    if let text = value as? String { return [text] }
    if let link = value as? URL { return [link.absoluteString] }
    switch value {
    case let face as RowFace: return face.parts.flatMap(strings) + strings(in: face.spoken)
    case let spoken as RowSpoken: return [spoken.label] + spoken.actions.flatMap { [$0.name] + strings(in: $0.kind) }
    case let kind as RowAction.Kind: if case .open(let link) = kind { return [link.absoluteString] } else { return [] }
    case let part as RowPart:
        switch part {
        case .inThread(let text), .system(let text), .call(let text), .note(let text), .warning(let text): return [text]
        case .header(let header):
            return [header.author.name, header.author.avatarUrl ?? "", header.time] + header.marks.map(\.words)
        case .collapsed(let line): return [line.text, line.show]
        case .text(let text): return text.blocks.flatMap(strings) + [text.mark?.words ?? ""]
        case .placeholder(let placeholder): return [placeholder.text]
        case .marks(let marks): return marks.map(\.words)
        case .attachments(let nodes): return nodes.flatMap(strings)
        case .reactions(let reactions):
            return reactions.chips.flatMap { [$0.emoji, $0.count] } + [reactions.more ?? ""]
        case .thread(let line): return [line.replies, line.lastReply ?? "", line.unread?.words ?? ""]
        case .failed(let line): return [line.text, line.reason ?? ""] + line.actions.map(\.name)
        }
    case let block as RichBlock:
        return strings(in: block.kind) + block.runs.flatMap { [$0.text, $0.link?.absoluteString ?? ""] }
    case let kind as RichKind:
        switch kind {
        case .code(let language): return [language ?? ""]
        case .item(let marker, _): return [marker]
        case .task(_, let words): return [words]
        case .paragraph, .heading, .bigEmoji, .rule: return []
        }
    case let node as AttachmentNode:
        let own: [String]
        switch node.look {
        case .file(let file)?:
            own =
                [
                    file.title, file.details ?? "", file.lock ?? "", file.picture?.address ?? "",
                    file.picture?.original ?? "",
                ]
                + file.caption.flatMap(strings)
        case .quote(let quote)?:
            own = [quote.author ?? "", quote.linkHost ?? "", quote.time ?? ""] + quote.text.flatMap(strings)
        case .card(let card)?:
            let words = [card.title, card.linkHost, card.address, card.source, card.site, card.link?.absoluteString]
            own =
                words.compactMap { $0 }
                + card.text.flatMap(strings)
        case .removed(let text)?: own = [text]
        case nil: own = []
        }
        return own + node.children.flatMap(strings)
    default: return []
    }
}
