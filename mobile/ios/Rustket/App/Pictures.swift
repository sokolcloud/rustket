import ImageIO
import RustketCore
import RustketKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers

typealias AvatarLoader = PictureLoader<UIImage>

/// How the app makes pictures of what its loader fetched.
enum Pictures {
    /// One picture at a time in the whole app, so that their memory does not add up, and on a thread of its own:
    /// a decoder that hangs holds up pictures and nothing else.
    private static let queue = DispatchQueue(
        label: "pictures", qos: .userInitiated, autoreleaseFrequency: .workItem)

    @MainActor
    static func loader() -> AvatarLoader { AvatarLoader(decode: decode) }

    /// A square of at most `pixels` a side out of the middle of the picture.
    @Sendable
    static func decode(_ asset: Asset, pixels: Int) async -> UIImage? {
        await withCheckedContinuation { done in
            queue.async { done.resume(returning: PictureFile(asset.bytes).flatMap { square($0, pixels: pixels) }) }
        }
    }

    private static func square(_ file: PictureFile, pixels: Int) -> UIImage? {
        // Nothing is kept of the file itself.
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(file.bytes as CFData, options),
            let type = CGImageSourceGetType(source) as String?,
            types(file.kind).contains(where: { $0.identifier == type }),
            let facts = CGImageSourceCopyPropertiesAtIndex(source, 0, options) as? [CFString: Any],
            let width = facts[kCGImagePropertyPixelWidth] as? Int,
            let height = facts[kCGImagePropertyPixelHeight] as? Int,
            file.fits(width: width, height: height)
        else { return nil }
        // The shorter side fills the square.
        let (short, long) = (min(width, height), max(width, height))
        let side = min(pixels, short)
        let thumbnail =
            [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: (long * side + short - 1) / short,
            ] as CFDictionary
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbnail) else { return nil }
        // Drawn anew: a file with 16 bits a colour would give a picture of twice the size.
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format).image { _ in
            UIImage(cgImage: image).draw(
                at: CGPoint(x: (side - image.width) / 2, y: (side - image.height) / 2))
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

/// Where the avatars of one workspace come from.
struct AvatarSource: Unprinted {
    let loader: AvatarLoader
    let server: String
}

extension AvatarSource: Equatable {
    static func == (one: Self, other: Self) -> Bool { one.loader === other.loader && one.server == other.server }
}

extension EnvironmentValues {
    /// Nil: only letters of our own.
    var avatars: AvatarSource? {
        get { self[AvatarsKey.self] }
        set { self[AvatarsKey.self] = newValue }
    }
}

private struct AvatarsKey: EnvironmentKey {
    static let defaultValue: AvatarSource? = nil
}
