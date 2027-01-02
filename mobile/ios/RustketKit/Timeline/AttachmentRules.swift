import Foundation
import RustketCore

/// The symbol of a file.
public enum FileSymbol: Hashable, CaseIterable, Sendable { case picture, audio, video, other }

/// An uploaded picture or file, as a line: nothing of it is loaded.
public struct FileLook: Equatable, Sendable, Unprinted {
    public let symbol: FileSymbol
    /// The file's name, or what kind of file it is.
    public let title: String
    /// "121 KB · PDF"; nil: neither is known.
    public let details: String?
    /// The words of the lock before the title; nil: it was not encrypted.
    public let lock: String?
    public internal(set) var caption: [RichBlock]
    /// What the symbol says, unless the title says it.
    let kind: String?
    let size: String?
    /// What a tap loads. Nil: nothing can be loaded.
    public let file: MessageFile?
    /// What stands below the line; nil: nothing.
    public let picture: PictureLook?

    /// The title for the ear and for a menu: without what could make it look like another one, as that of its page.
    public var spokenTitle: String {
        let clean = CopyName.clean(title)
        return clean.allSatisfy { $0 == "." } ? kind ?? title : clean
    }
}

/// A quoted message, behind a bar.
public struct QuoteLook: Equatable, Sendable, Unprinted {
    public let author: String?
    /// "(example.org)", where its link leads, which is no message of this server; to be shown whole.
    public let linkHost: String?
    public let time: String?
    public internal(set) var text: [RichBlock]
    /// Of the message it quotes, which can be in any room, or nowhere.
    public let messageId: String?
}

/// An integration's card or the preview of a link, behind a bar.
public struct CardLook: Equatable, Sendable, Unprinted {
    /// With a `link` it is drawn as one.
    public let title: String?
    public let link: URL?
    /// "(example.org)", where the link leads, when the title reads as another place; to be shown whole.
    public let linkHost: String?
    /// The address of the link, when the title does not say so: the title is the sender's.
    public let address: String?
    /// Who the card is from.
    public let source: String?
    /// Of a preview: the host that its link opens, and the name of the site; to be shown whole.
    public let site: String?
    public internal(set) var text: [RichBlock]
    /// The sender's link, also when it is not offered: a spoiler that covers it covers the card.
    let origin: URL?
}

public enum AttachmentLook: Equatable, Sendable, Unprinted {
    case file(FileLook)
    case quote(QuoteLook)
    case card(CardLook)
    /// The sentence in place of a file that was removed.
    case removed(String)
}

/// An attachment with those nested in it, which stand inside a quote or card.
public struct AttachmentNode: Equatable, Sendable, Unprinted {
    /// Nil: a card with nothing in it, of which only the `children` are drawn.
    public internal(set) var look: AttachmentLook?
    public internal(set) var children: [AttachmentNode]
}

public enum AttachmentRules {
    /// The facade's flat list as a tree: each one goes into the nearest one before it that is less deep.
    static func tree(_ list: [Attachment], in context: RowContext, budget: inout TextBudget) -> [AttachmentNode] {
        var index = 0
        return nodes(list, deeperThan: -1, from: &index, in: context, budget: &budget)
    }

    private static func nodes(
        _ list: [Attachment], deeperThan depth: Int, from index: inout Int, in context: RowContext,
        budget: inout TextBudget
    ) -> [AttachmentNode] {
        var nodes: [AttachmentNode] = []
        while index < list.count, Int(list[index].depth) > depth {
            let attachment = list[index]
            let look = look(attachment, number: index, in: context, budget: &budget)
            index += 1
            let children = Self.nodes(
                list, deeperThan: Int(attachment.depth), from: &index, in: context, budget: &budget)
            if look != nil || !children.isEmpty { nodes.append(AttachmentNode(look: look, children: children)) }
        }
        return nodes
    }

    private static func look(
        _ attachment: Attachment, number: Int, in context: RowContext, budget: inout TextBudget
    ) -> AttachmentLook? {
        let whole = MessageFile(attachment, number: number).flatMap { $0.hasAddress ? $0 : nil }
        let lock = attachment.encrypted ? context.texts.resolve(L10n.e2e_encrypted_file) : nil
        switch attachment.content {
        case .image(let url, let fullUrl, let width, let height, let mime, let size, let name, let caption):
            let place = PicturePlace.of(
                width: width.map { Int($0) }, height: height.map { Int($0) }, isInside: attachment.depth > 0)
            let picture = PictureLook(
                number: number, address: url, original: fullUrl, type: mime, name: name, place: place)
            return .file(
                file(.picture, name, size, lock, rich(caption, in: context, budget: &budget), context, whole, picture))
        case .file(_, let name, _, let size, let media, let caption):
            return .file(
                file(symbol(media), name, size, lock, rich(caption, in: context, budget: &budget), context, whole))
        case .quote(let author, _, let tsMs, let text, let messageId, let host):
            return .quote(
                QuoteLook(
                    author: SpokenRules.said(author), linkHost: inBrackets(host),
                    time: tsMs.flatMap(context.recent),
                    text: rich(text, in: context, budget: &budget), messageId: messageId.flatMap(SpokenRules.said)))
        case .card(let title, let link, let author, let text, let host):
            return card(title: title, link: link, host: host, source: author, budget: &budget) {
                rich(text, in: context, budget: &$0)
            }
        case .linkPreview(let url, let title, let description, let site):
            return card(title: title, link: url, site: site, budget: &budget) { plain(description, budget: &$0) }
        case .removed:
            return .removed(context.texts.resolve(L10n.room_render_file_removed))
        }
    }

    private static func file(
        _ symbol: FileSymbol, _ name: String?, _ size: UInt64?, _ lock: String?, _ caption: [RichBlock],
        _ context: RowContext, _ whole: MessageFile?, _ picture: PictureLook? = nil
    ) -> FileLook {
        let name = name.flatMap(SpokenRules.said)
        let kind = context.texts.resolve(kindText(symbol))
        let size = size.flatMap { self.size($0, context) }
        let details = [size, fileExtension(name)].compactMap { $0 }
        return FileLook(
            symbol: symbol, title: name ?? kind, details: details.isEmpty ? nil : details.joined(separator: " · "),
            lock: lock, caption: caption, kind: name == nil ? nil : kind, size: size, file: whole,
            picture: picture)
    }

    private static func inBrackets(_ host: String?) -> String? { host.flatMap(SpokenRules.said).map { "(\($0))" } }

    /// The link is offered only with its host and its address in whole: one whose place is too long to be shown, or
    /// that the budget has no room for, is left out.
    private static func card(
        title: String?, link: String?, host: String? = nil, source: String? = nil, site: String? = nil,
        budget: inout TextBudget,
        text: (inout TextBudget) -> [RichBlock]
    ) -> AttachmentLook? {
        let title = title.flatMap(SpokenRules.said)
        let source = source.flatMap(SpokenRules.said)
        let site = site.flatMap(SpokenRules.said)
        let host = inBrackets(host)
        let origin = LinkRules.link(link)
        var address = origin.flatMap(LinkRules.words)
        if origin != nil, address == nil { budget.leaveOut() }
        if let whole = address, !budget.takeWhole((host ?? "") + whole) { address = nil }
        let link = address == nil ? nil : origin
        let text = text(&budget)
        guard title != nil || source != nil || site != nil || link != nil || !text.isEmpty else { return nil }
        // A link always has words to tap.
        return .card(
            CardLook(
                title: title ?? address, link: link, linkHost: link == nil ? nil : host,
                address: title == nil || title == address ? nil : address, source: source, site: site, text: text,
                origin: origin))
    }

    private static func rich(_ text: RichText?, in context: RowContext, budget: inout TextBudget) -> [RichBlock] {
        let blocks = text.map { RichRules.blocks($0, in: context, budget: &budget) } ?? []
        return RichRules.hasContent(blocks) ? blocks : []
    }

    private static func plain(_ text: String?, budget: inout TextBudget) -> [RichBlock] {
        guard let text = text.flatMap(SpokenRules.said) else { return [] }
        let kept = budget.take(text)
        if kept.isEmpty { return [] }
        return [RichBlock(.paragraph, [RichRun(budget.isCut ? kept + RichRules.ellipsis : kept)])]
    }

    static func symbol(_ media: FileMedia) -> FileSymbol {
        switch media {
        case .audio: return .audio
        case .video: return .video
        case .other: return .other
        }
    }

    static func kindText(_ symbol: FileSymbol) -> LocalizedText {
        switch symbol {
        case .picture: return L10n.preview_image
        case .audio: return L10n.preview_audio
        case .video: return L10n.preview_video
        case .other: return L10n.room_render_file
        }
    }

    /// In capitals ("PDF"); nil without a short one.
    static func fileExtension(_ name: String?) -> String? {
        guard let name, let dot = name.lastIndex(of: "."), dot != name.startIndex else { return nil }
        let letters = name[name.index(after: dot)...].unicodeScalars
        guard !letters.isEmpty, letters.count <= 8,
            letters.allSatisfy({ $0.properties.isAlphabetic || $0.properties.generalCategory == .decimalNumber })
        else { return nil }
        return String(letters).uppercased()
    }

    /// "1.5 MB", counted by 1024, with one decimal below 10; nil for a size that no file has.
    static func size(_ bytes: UInt64, _ context: RowContext) -> String? {
        guard bytes <= UInt64(Int64.max) else { return nil }
        let units = [L10n.room_panel_size_b, L10n.room_panel_size_kb, L10n.room_panel_size_mb, L10n.room_panel_size_gb]
        var value = Double(bytes)
        var unit = 0
        while value >= 1024, unit < units.count - 1 {
            value /= 1024
            unit += 1
        }
        let number = context.formats.number(value, decimals: unit > 0 && value < 10 ? 1 : 0)
        return "\(number) \(context.texts.resolve(units[unit]))"
    }

    static func pictures(_ nodes: [AttachmentNode]) -> [PictureLook] {
        nodes.flatMap { node in
            if case .file(let file)? = node.look, let picture = file.picture {
                return [picture] + pictures(node.children)
            }
            return pictures(node.children)
        }
    }

    /// The emoji that are drawn as pictures.
    static func emoji(_ nodes: [AttachmentNode]) -> Set<EmojiLook> {
        nodes.reduce(into: []) { all, node in
            if let look = node.look { all.formUnion(RichRules.emoji(text(of: look))) }
            all.formUnion(emoji(node.children))
        }
    }

    // MARK: Spoilers

    static func hasSpoiler(_ nodes: [AttachmentNode]) -> Bool {
        nodes.contains { node in
            hasSpoiler(node.children) || node.look.map { RichRules.hasSpoiler(text(of: $0)) } ?? false
        }
    }

    /// `links`: the cards of these are left out, with what is nested in them.
    static func covered(_ nodes: [AttachmentNode], without links: Set<URL>) -> [AttachmentNode] {
        nodes.compactMap { node in
            if case .card(let card)? = node.look, let link = card.origin, links.contains(link) { return nil }
            return AttachmentNode(look: node.look.map(covered), children: covered(node.children, without: links))
        }
    }

    /// The links of cards and previews that stand behind a spoiler too: a card would tell what is covered. Read
    /// from the message, since a cut takes links away.
    static func linksBehindSpoilers(_ row: MessageRow) -> Set<URL> {
        var cards: Set<String> = []
        var texts: [RichText] = []
        if case .rich(let text, _) = row.body { texts.append(text) }
        for attachment in row.attachments {
            switch attachment.content {
            case .image(_, _, _, _, _, _, _, let text), .file(_, _, _, _, _, let text), .quote(_, _, _, let text, _, _):
                if let text { texts.append(text) }
            case .card(_, let link, _, let text, _):
                if let link { cards.insert(link) }
                if let text { texts.append(text) }
            case .linkPreview(let url, _, _, _): cards.insert(url)
            case .removed: break
            }
        }
        if cards.isEmpty { return [] }
        var links: Set<URL> = []
        for text in texts {
            for block in text.blocks {
                for span in block.spans where span.spoiler {
                    guard let address = span.link.map(LinkRules.withoutUser), cards.contains(address) else { continue }
                    if let link = LinkRules.link(address) { links.insert(link) }
                }
            }
        }
        return links
    }

    private static func covered(_ look: AttachmentLook) -> AttachmentLook {
        switch look {
        case .file(var file):
            file.caption = RichRules.covered(file.caption)
            return .file(file)
        case .quote(var quote):
            quote.text = RichRules.covered(quote.text)
            return .quote(quote)
        case .card(var card):
            card.text = RichRules.covered(card.text)
            return .card(card)
        case .removed: return look
        }
    }

    private static func text(of look: AttachmentLook) -> [RichBlock] {
        switch look {
        case .file(let file): return file.caption
        case .quote(let quote): return quote.text
        case .card(let card): return card.text
        case .removed: return []
        }
    }
}
