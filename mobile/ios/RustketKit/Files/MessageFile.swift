import RustketCore

/// Where a file stands: its message, and its number among the attachments. An address can be another one at any time.
public struct FilePlace: Hashable, Sendable, Unprinted {
    public let message: String
    public let number: Int

    public init(message: String, number: Int) {
        self.message = message
        self.number = number
    }
}

/// A picture or file of a message as it can be loaded: the whole one, not the small picture of a row.
public struct MessageFile: Equatable, Sendable, Unprinted {
    /// The place of its attachment among those of the message.
    public let number: Int
    public let kind: FileSymbol
    /// Empty: there is none.
    let address: String
    /// The sender's.
    let name: String?
    /// What the message calls it, which decides nothing: `LocalFile.type` does.
    let type: String?
    /// As the message says, if it does.
    let bytes: UInt64?

    var hasAddress: Bool { !address.isEmpty }

    /// Only the same address is the same file. What stands behind "#" names the key of an encrypted one: that changes
    /// with the file's number in its message and with each start of the core.
    func isSame(as other: MessageFile) -> Bool { hasAddress && plainAddress == other.plainAddress }

    var plainAddress: Substring { address.prefix { $0 != "#" } }

    /// Nil: no file.
    init?(_ attachment: Attachment, number: Int) {
        switch attachment.content {
        case .image(_, let fullUrl, _, _, let mime, let size, let name, _):
            self.init(number: number, kind: .picture, address: fullUrl, name: name, type: mime, bytes: size)
        case .file(let url, let name, let mime, let size, let media, _):
            self.init(
                number: number, kind: AttachmentRules.symbol(media), address: url, name: name, type: mime, bytes: size)
        case .quote, .card, .linkPreview, .removed: return nil
        }
    }

    init(number: Int, kind: FileSymbol, address: String, name: String?, type: String?, bytes: UInt64?) {
        self.number = number
        self.kind = kind
        self.address = address
        self.name = name
        self.type = type
        self.bytes = bytes
    }
}
