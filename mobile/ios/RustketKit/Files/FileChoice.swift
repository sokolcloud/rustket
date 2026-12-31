import RustketCore

/// A file of a message itself, as its menu and VoiceOver offer it: none of a quoted message, which has its own.
public struct FileChoice: Equatable, Sendable, Unprinted {
    /// The place of its attachment among those of the message.
    public var number: Int { file.number }
    public let file: MessageFile
    /// Tells it from the others; nil: it is the only one.
    let name: String?
    /// Its action needs no name: the only file of the message, or the only one that is no picture.
    let isAlone: Bool
    /// The row has a place for its picture.
    let isDrawn: Bool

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
            let others = file.kind == .picture ? looks.count : looks.count { $0.file?.kind != .picture }
            return FileChoice(
                file: file, name: looks.count == 1 ? nil : name, isAlone: others == 1, isDrawn: look.picture != nil)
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
