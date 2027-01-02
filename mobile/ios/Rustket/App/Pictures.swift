import ImageIO
import RustketCore
import RustketKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import os

typealias AvatarLoader = PictureLoader<UIImage>

/// One for the avatars, one for the pictures of messages and one for the servers' own emoji.
@MainActor
struct PictureLoaders {
    let avatars = Pictures.loader()
    let messages = PictureLoader<UIImage>(.messages(size: Pictures.bytes, decode: Pictures.whole))
    let emoji = PictureLoader<UIImage>(.emoji(size: Pictures.bytes, decode: Pictures.emoji))

    /// When the system wants memory.
    func empty() {
        avatars.emptyCache()
        messages.emptyCache()
        emoji.emptyCache()
    }
}

/// How the app makes pictures of what its loaders fetched.
enum Pictures {
    /// One picture at a time in the whole app, so that their memory does not add up, and on a thread of its own:
    /// a decoder that hangs holds up pictures and nothing else.
    private static let queue = PictureQueue()

    /// Of avatars.
    @MainActor
    static func loader() -> AvatarLoader { AvatarLoader(decode: decode) }

    /// A square of at most `pixels` a side out of the middle of the picture.
    @Sendable
    static func decode(_ asset: Asset, pixels: Int) async -> UIImage? {
        await made(.row) { DecodableFile(asset.bytes).flatMap { square($0, pixels: pixels) } }
    }

    /// The whole picture, with no side longer than `pixels` or than in the file.
    @Sendable
    static func whole(_ asset: Asset, pixels: Int) async -> UIImage? {
        await made(.row) { DecodableFile(asset.bytes).flatMap { whole($0, pixels: pixels) } }
    }

    /// A square with the whole picture in its middle, no side longer than `pixels` or than in the file. What it leaves
    /// free is clear.
    @Sendable
    static func emoji(_ asset: Asset, pixels: Int) async -> UIImage? {
        await made(.row) { DecodableFile(asset.bytes).flatMap { inSquare($0, pixels: pixels) } }
    }

    /// The same of a file on the disk, for the viewer: before the ones of the rows that wait.
    @Sendable
    static func large(_ path: String, pixels: Int) async -> UIImage? {
        let isGivenUp = OSAllocatedUnfairLock(initialState: false)
        return await withTaskCancellationHandler {
            await made(.viewer) {
                // It may have waited long.
                isGivenUp.withLock { $0 } ? nil : large(of: path, pixels: pixels)
            }
        } onCancel: {
            isGivenUp.withLock { $0 = true }
        }
    }

    /// The same for a small picture, in its turn.
    @Sendable
    static func small(_ file: URL, pixels: Int) async -> UIImage? {
        await made(.row) { large(of: file.path, pixels: pixels) }
    }

    private static func large(of path: String, pixels: Int) -> UIImage? {
        guard let file = try? Data(contentsOf: URL(fileURLWithPath: path), options: .mappedIfSafe) else {
            return nil
        }
        return DecodableFile(file).flatMap { whole($0, pixels: pixels) }
    }

    /// The memory that a picture takes.
    @Sendable
    static func bytes(_ image: UIImage) -> Int { image.cgImage.map { $0.bytesPerRow * $0.height } ?? 0 }

    private static func made(_ rank: PictureQueue.Rank, _ make: @escaping @Sendable () -> UIImage?) async -> UIImage? {
        await withCheckedContinuation { done in queue.add(rank) { done.resume(returning: make()) } }
    }

    /// A file that the decoder may see.
    private struct DecodableFile {
        let source: CGImageSource
        let width, height: Int

        init?(_ bytes: Data) {
            guard let file = PictureFile(bytes) else { return nil }
            // Nothing is kept of the file itself.
            let options = [kCGImageSourceShouldCache: false] as CFDictionary
            guard let source = CGImageSourceCreateWithData(file.bytes as CFData, options),
                let type = CGImageSourceGetType(source) as String?,
                Pictures.types(file.kind).contains(where: { $0.identifier == type }),
                let facts = CGImageSourceCopyPropertiesAtIndex(source, 0, options) as? [CFString: Any],
                let width = facts[kCGImagePropertyPixelWidth] as? Int,
                let height = facts[kCGImagePropertyPixelHeight] as? Int,
                file.fits(width: width, height: height)
            else { return nil }
            (self.source, self.width, self.height) = (source, width, height)
        }

        /// Upright, with its longer side of so many pixels.
        func made(longer pixels: Int) -> CGImage? {
            let thumbnail =
                [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceShouldCacheImmediately: true,
                    kCGImageSourceThumbnailMaxPixelSize: pixels,
                ] as CFDictionary
            return CGImageSourceCreateThumbnailAtIndex(source, 0, thumbnail)
        }
    }

    private static func square(_ file: DecodableFile, pixels: Int) -> UIImage? {
        // The shorter side fills the square.
        let (short, long) = (min(file.width, file.height), max(file.width, file.height))
        let side = min(pixels, short)
        guard let image = file.made(longer: (long * side + short - 1) / short) else { return nil }
        return drawn(image, width: side, height: side)
    }

    private static func whole(_ file: DecodableFile, pixels: Int) -> UIImage? {
        guard let image = file.made(longer: min(pixels, max(file.width, file.height))) else { return nil }
        return drawn(image, width: image.width, height: image.height)
    }

    private static func inSquare(_ file: DecodableFile, pixels: Int) -> UIImage? {
        let side = min(pixels, max(file.width, file.height))
        return file.made(longer: side).map { drawn($0, width: side, height: side) }
    }

    /// Anew, with its middle in that of the new one: a file with 16 bits a colour would give one of twice the size.
    static func drawn(_ image: CGImage, width: Int, height: Int) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image { _ in
            UIImage(cgImage: image).draw(
                at: CGPoint(x: (width - image.width) / 2, y: (height - image.height) / 2))
        }
    }

    /// What the system must take the file for, too.
    private static func types(_ kind: PictureFile.Kind) -> [UTType] {
        switch kind {
        case .png: return [.png]
        case .jpeg: return [.jpeg]
        case .gif: return [.gif]
        case .webP: return [.webP]
        }
    }
}

/// Works one after the other on a thread of its own: those of the first rank before all others, and in their order
/// within a rank.
final class PictureQueue: @unchecked Sendable {
    enum Rank: Int, CaseIterable {
        case viewer
        case row
    }

    private let queue = DispatchQueue(label: "pictures", qos: .userInitiated, autoreleaseFrequency: .workItem)
    private let lock = NSLock()
    private var waiting: [Rank: [@Sendable () -> Void]] = [:]

    func add(_ rank: Rank, _ work: @escaping @Sendable () -> Void) {
        lock.withLock { waiting[rank, default: []].append(work) }
        // Not this work, but whichever is the next one by then.
        queue.async { [self] in next()?() }
    }

    private func next() -> (@Sendable () -> Void)? {
        lock.withLock {
            guard let rank = Rank.allCases.first(where: { waiting[$0]?.isEmpty == false }) else { return nil }
            return waiting[rank]?.removeFirst()
        }
    }
}

/// Where the pictures of one workspace come from.
struct PictureSource: Unprinted {
    let loader: PictureLoader<UIImage>
    let server: String
}

typealias AvatarSource = PictureSource

extension PictureSource: Equatable {
    static func == (one: Self, other: Self) -> Bool { one.loader === other.loader && one.server == other.server }
}

extension EnvironmentValues {
    /// Nil: only letters of our own.
    var avatars: AvatarSource? {
        get { self[AvatarsKey.self] }
        set { self[AvatarsKey.self] = newValue }
    }

    /// The servers' own emoji. Nil: their words are drawn.
    var emoji: PictureSource? {
        get { self[EmojiKey.self] }
        set { self[EmojiKey.self] = newValue }
    }

    /// Of messages. Nil: their places stay empty.
    var pictures: PictureSource? {
        get { self[PicturesKey.self] }
        set { self[PicturesKey.self] = newValue }
    }
}

private struct AvatarsKey: EnvironmentKey {
    static let defaultValue: PictureSource? = nil
}

private struct EmojiKey: EnvironmentKey {
    static let defaultValue: PictureSource? = nil
}

private struct PicturesKey: EnvironmentKey {
    static let defaultValue: PictureSource? = nil
}
