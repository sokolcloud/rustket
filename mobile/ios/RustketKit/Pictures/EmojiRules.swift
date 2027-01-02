import Foundation

/// How large one of the server's own emoji is made. One size for reactions and ordinary words, so that none is fetched
/// and made twice in a row.
public enum EmojiSize: Hashable, CaseIterable, Sendable {
    case small
    /// Alone in its message, or in one of the largest texts.
    case large

    /// A side, in pixels.
    public var pixels: Int { self == .small ? 108 : 216 }

    fileprivate var other: EmojiSize { self == .small ? .large : .small }

    public init(isBig: Bool = false, inLargestText: Bool) { self = isBig || inLargestText ? .large : .small }
}

/// One of the server's own emoji that a row shows, in its words or as a reaction.
public struct EmojiLook: Hashable, Sendable, Unprinted {
    public let address: String
    /// It stands alone in its message, or is a reaction to one in which it does: one picture for both.
    public let isBig: Bool

    public init(address: String, isBig: Bool = false) {
        self.address = address
        self.isBig = isBig
    }
}

/// How many of them a row draws, since a member writes it: in the order of the row, its reactions last. The others stay
/// words.
struct EmojiBudget {
    static let mostAddresses = 24
    static let mostPlaces = 60

    private var addresses: Set<String> = []
    private var places = 0

    /// Whether one more of this address is drawn. Nil and an empty address have no picture.
    mutating func take(_ address: String?) -> Bool {
        guard let address, !address.isEmpty, places < Self.mostPlaces else { return false }
        guard addresses.contains(address) || addresses.count < Self.mostAddresses else { return false }
        addresses.insert(address)
        places += 1
        return true
    }
}

/// The emoji of the row that is drawn: one place for each address and size, however often it stands there.
@MainActor
public final class RowEmoji<Picture: Sendable> {
    private struct Key: Hashable, Unprinted {
        let address: String
        let size: EmojiSize
    }

    private var viewers: [Key: PictureViewer<Picture>] = [:]
    /// The addresses in whose places words stand.
    private var worded: Set<String> = []

    public init() {}

    /// What stands in its place; it is fetched if need be. Whoever asks is drawn anew when it comes or fails.
    /// Until it is there the other size stands in for it, if that is in the memory. One that failed is `failed` until
    /// it is there: words that could be read do not go for an empty place.
    public func look(
        _ emoji: EmojiLook, inLargestText: Bool, from loader: PictureLoader<Picture>, server: String
    ) -> PictureLoader<Picture>.Look {
        let key = Key(address: emoji.address, size: EmojiSize(isBig: emoji.isBig, inLargestText: inLargestText))
        let viewer = viewers[key] ?? PictureViewer()
        viewers[key] = viewer
        let look = viewer.look(from: loader, server: server, address: key.address, pixels: key.size.pixels)
        switch look {
        case .there:
            worded.remove(key.address)
            return look
        case .never:
            worded.insert(key.address)
            return look
        case .loading, .failed:
            if let other = loader.inMemory(server: server, address: key.address, pixels: key.size.other.pixels) {
                worded.remove(key.address)
                return .there(other)
            }
            if case .failed = look { worded.insert(key.address) }
            return worded.contains(key.address) ? .failed : .loading
        }
    }

    /// The row has only these from now on.
    func keep(_ emoji: Set<EmojiLook>, inLargestText: Bool) {
        let keys = Set(
            emoji.map { Key(address: $0.address, size: EmojiSize(isBig: $0.isBig, inLargestText: inLargestText)) })
        for key in viewers.keys where !keys.contains(key) { viewers.removeValue(forKey: key)?.leave() }
        worded.formIntersection(emoji.map(\.address))
    }

    public func comesBack() { for viewer in viewers.values { viewer.comesBack() } }

    /// Nobody sees them any more.
    public func leave() { for viewer in viewers.values { viewer.leave() } }
}
