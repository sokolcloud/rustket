#if canImport(ImageIO)
    import CoreGraphics
    import Foundation
    import ImageIO

    /// A picture as the system reads it.
    struct SystemPicture {
        private let source: CGImageSource
        /// The system's name of its kind.
        let type: String
        /// Of the pixels as they lie in the file.
        let width: Int
        let height: Int
        let notes: PictureNotes
        private let hasAlpha: Bool

        /// The most pixels that are made anew: about twelve bytes of memory each.
        static let mostPixels = 40_000_000
        /// Of a file with more pictures than these the first are asked for their place.
        private static let mostPictures = 16

        init?(_ file: Data) {
            guard let source = CGImageSourceCreateWithData(file as CFData, nil),
                let type = CGImageSourceGetType(source) as String?,
                let all = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                let width = all[kCGImagePropertyPixelWidth] as? Int, width > 0,
                let height = all[kCGImagePropertyPixelHeight] as? Int, height > 0
            else { return nil }
            self.source = source
            self.type = type
            self.width = width
            self.height = height
            let exif = all[kCGImagePropertyExifDictionary] as? [CFString: Any]
            notes = PictureNotes(
                turn: all[kCGImagePropertyOrientation] as? Int ?? 1,
                date: exif?[kCGImagePropertyExifDateTimeOriginal] as? String)
            hasAlpha = all[kCGImagePropertyHasAlpha] as? Bool ?? false
        }

        /// Width and height as it is shown.
        var shown: (width: Int, height: Int) { notes.turn > 4 ? (height, width) : (width, height) }

        var isHEIF: Bool { ["public.heic", "public.heif"].contains(type) }

        /// The words for a place in XMP and IPTC, as the system names them.
        private static let words: Set<String> = [
            "photoshop:City", "photoshop:State", "photoshop:Country", "Iptc4xmpCore:Location",
            "Iptc4xmpCore:CountryCode", "Iptc4xmpExt:LocationCreated", "Iptc4xmpExt:LocationShown",
        ]

        func namesPlace(isMoving: Bool) -> Bool {
            // The frames of a picture that moves have no words of their own, and to count them takes its time.
            let count = isMoving ? 1 : min(CGImageSourceGetCount(source), Self.mostPictures)
            return (0..<count).contains { number in
                let all = CGImageSourceCopyPropertiesAtIndex(source, number, nil) as? [CFString: Any]
                if all?[kCGImagePropertyGPSDictionary] != nil { return true }
                guard let tags = CGImageSourceCopyMetadataAtIndex(source, number, nil) else { return false }
                var isNamed = false
                CGImageMetadataEnumerateTagsUsingBlock(tags, nil, nil) { path, _ in
                    let path = path as String
                    isNamed = path.hasPrefix("exif:GPS") || Self.words.contains(path)
                    return !isNamed
                }
                return isNamed
            }
        }

        /// The same pixels in a file of the same kind with the notes alone. Nil: the system cannot do it.
        func copied() -> Data? {
            let tags = CGImageMetadataCreateMutable()
            func set(_ dictionary: CFString, _ key: CFString, _ value: Any) {
                CGImageMetadataSetValueMatchingImageProperty(tags, dictionary, key, value as CFTypeRef)
            }
            set(kCGImagePropertyTIFFDictionary, kCGImagePropertyTIFFOrientation, notes.turn)
            if let date = notes.date {
                set(kCGImagePropertyExifDictionary, kCGImagePropertyExifDateTimeOriginal, date)
            }
            let options = [kCGImageDestinationMetadata: tags, kCGImageDestinationMergeMetadata: false] as CFDictionary
            return Self.written(type) { CGImageDestinationCopyImageSource($0, source, options, nil) }
        }

        /// A new picture of the pixels alone, upright, with its colours: PNG if something in it is clear, else JPEG.
        /// Nil: too large, or the system cannot do it.
        func compressed() -> Data? {
            guard width <= Self.mostPixels / height else { return nil }
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: max(width, height),
                kCGImageSourceShouldCacheImmediately: true,
            ]
            guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
                (image.width, image.height) == shown
            else { return nil }
            return Self.written(hasAlpha ? "public.png" : "public.jpeg") {
                let quality = [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary
                CGImageDestinationAddImage($0, image, quality)
                return CGImageDestinationFinalize($0)
            }
        }

        private static func written(_ type: String, _ write: (CGImageDestination) -> Bool) -> Data? {
            let data = NSMutableData()
            guard let destination = CGImageDestinationCreateWithData(data, type as CFString, 1, nil),
                write(destination)
            else { return nil }
            return data as Data
        }
    }
#endif
