import Foundation

/// The place of a message's picture in its row, in points: the same before, with and without the picture.
public struct PicturePlace: Equatable, Sendable {
    public let width, height: Double

    private static let least = 16.0

    /// The sides that a record claims, shrunk and never grown. `isInside` a quote or a card there is half as much room.
    static func of(width: Int?, height: Int?, isInside: Bool = false) -> PicturePlace {
        let part = isInside ? 0.5 : 1
        guard let width, let height, width > 0, height > 0 else {
            return PicturePlace(width: 240 * part, height: 180 * part)
        }
        let (widest, highest) = (280 * part, 300 * part)
        let scale = min(widest / Double(width), highest / Double(height), 1)
        func side(_ claimed: Int, _ most: Double) -> Double {
            min(max((Double(claimed) * scale).rounded(), least), most)
        }
        return PicturePlace(width: side(width, widest), height: side(height, highest))
    }

    /// In a row that may be narrower.
    public func within(_ width: Double) -> PicturePlace {
        guard width < self.width else { return self }
        return PicturePlace(width: max(width, Self.least), height: max(height * width / self.width, Self.least))
    }

    public var longer: Double { max(width, height) }
    public var shorter: Double { min(width, height) }
}

/// What a row draws where the server has no smaller picture: the file itself.
public struct WholeFile: Hashable, Sendable, Unprinted {
    /// The sender's, by which the core finds it on the disk.
    let name: String?
}

/// A picture of a message.
public struct PictureLook: Equatable, Sendable, Unprinted {
    /// The place of its attachment among those of the message.
    public let number: Int
    public let address: String
    /// Of the whole file, which can be larger than the one of the row.
    public let original: String?
    /// Nil: a smaller one, or an encrypted file, which no row alone brings to the disk in the clear.
    let whole: WholeFile?
    public let place: PicturePlace

    /// Nil: no picture, only the line of a file. An SVG is never drawn.
    init?(number: Int, address: String, original: String, type: String?, name: String? = nil, place: PicturePlace) {
        guard !address.isEmpty, type?.lowercased() != "image/svg+xml" else { return nil }
        self.number = number
        self.address = address
        self.original = original.isEmpty ? nil : original
        whole = address == original && !address.contains("#") ? WholeFile(name: name) : nil
        self.place = place
    }
}

/// What stands in the place of a picture.
public enum PictureShown: Hashable, CaseIterable, Sendable {
    case loading
    case bitmap
    /// It may pass: a tap asks for it again.
    case failed
    /// It can never be shown.
    case file
}

/// What a tap on a picture does.
public enum PictureTap: Hashable, CaseIterable, Sendable {
    case viewer
    case retry
    /// What a tap on any other file does.
    case file
    case none

    public static func on(_ shown: PictureShown, hasOriginal: Bool) -> PictureTap {
        switch shown {
        case .loading, .bitmap: return hasOriginal ? .viewer : .none
        case .failed: return .retry
        case .file: return .file
        }
    }
}
