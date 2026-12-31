import RustketCore

/// A file of a message itself, as its menu and VoiceOver offer it: none of a quoted message, which has its own.
public struct FileChoice: Equatable, Sendable, Unprinted {
    /// The place of its attachment among those of the message.
    public var number: Int { file.number }
    public let file: MessageFile
    /// Tells it from the others; nil: it is the only one.
    let name: String?
    /// The only one of its kind: a picture, or another file.
    let isAlone: Bool

    /// "Share file", "Share plan.pdf".
    public var share: LocalizedText {
        name.map { L10n.mobile_files_share_named(name: $0) } ?? L10n.mobile_files_share_file
    }

    /// `verb` with the name where another one would sound the same.
    public func named(_ verb: LocalizedText, in texts: Texts) -> String {
        let verb = texts.resolve(verb)
        guard !isAlone, let name else { return verb }
        return "\(verb) (\(name))"
    }

    /// The most of one message.
    static let most = 50
    private static let longest = 100

    static func of(_ nodes: [AttachmentNode]) -> [FileChoice] {
        let looks = files(nodes).prefix(most)
        var taken: Set<String> = []
        return looks.compactMap { look in
            guard let file = look.file else { return nil }
            let whole = look.spokenTitle
            let title = whole.count > longest ? whole.prefix(longest) + RichRules.ellipsis : whole
            var (name, number) = (title, 1)
            while !taken.insert(name).inserted {
                number += 1
                name = "\(title) \(number)"
            }
            let isPicture = file.kind == .picture
            return FileChoice(
                file: file, name: looks.count == 1 ? nil : name,
                isAlone: looks.count { ($0.file?.kind == .picture) == isPicture } == 1)
        }
    }

    private static func files(_ nodes: [AttachmentNode]) -> [FileLook] {
        nodes.flatMap { node -> [FileLook] in
            switch node.look {
            case .quote?: return []
            case .file(let look)? where look.file != nil: return [look] + files(node.children)
            default: return files(node.children)
            }
        }
    }
}
