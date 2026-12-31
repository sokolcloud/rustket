import Foundation

/// What a file is, by its first bytes: a name or a type that somebody gives says nothing.
enum MediaKind: Equatable {
    case picture
    case film(isQuickTime: Bool)

    /// As many bytes as `init` reads.
    static let headLength = 512

    /// `picture` is also what is not known: the system's word follows.
    init(head: Data) {
        var file = Cursor(head)
        guard let length = file.big(4), let name = file.name() else {
            self = .picture
            return
        }
        switch name {
        case "ftyp":
            let brands = Cursor(file.take(min(max(length - 8, 0), file.left)) ?? Data())
            self =
                Self.isStill(brands) ? .picture : .film(isQuickTime: head.dropFirst(8).starts(with: Data("qt  ".utf8)))
        // Films from before there was "ftyp".
        case "moov", "mdat", "wide", "free", "skip", "pnot": self = .film(isQuickTime: true)
        default: self = .picture
        }
    }

    /// HEIC, HEIF and AVIF have the boxes of a film.
    private static func isStill(_ brands: Cursor) -> Bool {
        var file = brands
        guard let brand = file.name() else { return false }
        return ["heic", "heix", "heim", "heis", "hevc", "hevx", "mif1", "mif2", "msf1", "avif", "avis"].contains(brand)
    }
}
