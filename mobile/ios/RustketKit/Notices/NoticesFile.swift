import Foundation

/// What the page of the third-party notices shows.
public enum NoticesState: Equatable, Sendable {
    case loading
    case shown([NoticeBlock])
    case failed
}

/// The file with the third-party notices, which `build-rust.sh` makes with the device's library.
public struct NoticesFile: Sendable {
    /// For as long as the app runs; nil: this build has none.
    public static let bundled = NoticesFile(in: .main)

    private let bytes: @Sendable () throws -> Data

    public init(_ bytes: @escaping @Sendable () throws -> Data) { self.bytes = bytes }

    init?(in bundle: Bundle) {
        guard let url = bundle.url(forResource: "THIRD-PARTY-NOTICES", withExtension: "txt") else { return nil }
        self.init { try Data(contentsOf: url) }
    }

    /// Read and cut off the main actor; nothing keeps the text but the caller. Bytes that are no UTF-8 are shown as such
    /// and take nothing else with them.
    public func read() async -> NoticesState {
        await Task.detached(priority: .userInitiated) { [bytes] in
            do {
                let blocks = NoticeBlocks.split(String(decoding: try bytes(), as: UTF8.self))
                return blocks.isEmpty ? .failed : .shown(blocks)
            } catch {
                return .failed
            }
        }.value
    }
}
