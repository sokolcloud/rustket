#if canImport(ImageIO)
    import CoreGraphics
    import Foundation
    import ImageIO

    /// A picture as the system reads it.
    struct SystemPicture {
        private let source: CGImageSource
        /// Which picture of the file a person sees.
        private let number: Int
        /// Whether the file has one picture alone, as far as it was asked: not of the kinds that `PlaceWalk` knows.
        let isAlone: Bool
        /// The system's name of its kind.
        let type: String
        /// Of the pixels as they lie in the file.
        let width: Int
        let height: Int
        let notes: PictureNotes
        private let hasAlpha: Bool
        /// More than eight bits for each colour of a dot.
        private let isDeep: Bool

        /// Of a file with more pictures than these the first are asked for their place.
        private static let mostPictures = 16

        init?(_ file: Data) {
            guard let source = CGImageSourceCreateWithData(file as CFData, nil),
                let type = CGImageSourceGetType(source) as String?
            else { return nil }
            // To count the frames of a WebP takes their square, and its first is the one that is seen.
            let isWalked = ["public.jpeg", "public.png", "com.compuserve.gif", "org.webmproject.webp"].contains(type)
            let number = isWalked ? 0 : CGImageSourceGetPrimaryImageIndex(source)
            guard let all = CGImageSourceCopyPropertiesAtIndex(source, number, nil) as? [CFString: Any],
                let width = all[kCGImagePropertyPixelWidth] as? Int, width > 0,
                let height = all[kCGImagePropertyPixelHeight] as? Int, height > 0
            else { return nil }
            self.source = source
            self.number = number
            isAlone = isWalked || CGImageSourceGetCount(source) == 1
            self.type = type
            self.width = width
            self.height = height
            let exif = all[kCGImagePropertyExifDictionary] as? [CFString: Any]
            notes = PictureNotes(
                turn: all[kCGImagePropertyOrientation] as? Int ?? 1,
                date: exif?[kCGImagePropertyExifDateTimeOriginal] as? String)
            hasAlpha = all[kCGImagePropertyHasAlpha] as? Bool ?? false
            isDeep = all[kCGImagePropertyDepth] as? Int ?? 8 > 8
        }

        /// Width and height as it is shown.
        var shown: (width: Int, height: Int) { notes.shown(width, height) }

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
                if isHEIF, Self.beside.contains(where: { hasForeignWords(beside: number, $0) }) { return true }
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

        /// Maps of light and depth and mattes that lie beside the pixels of a HEIC, each with notes of its own. They
        /// are copied as they are.
        private static var beside: [CFString] {
            var kinds = [
                kCGImageAuxiliaryDataTypeHDRGainMap, kCGImageAuxiliaryDataTypeDepth, kCGImageAuxiliaryDataTypeDisparity,
                kCGImageAuxiliaryDataTypePortraitEffectsMatte, kCGImageAuxiliaryDataTypeSemanticSegmentationSkinMatte,
                kCGImageAuxiliaryDataTypeSemanticSegmentationHairMatte,
                kCGImageAuxiliaryDataTypeSemanticSegmentationTeethMatte,
                kCGImageAuxiliaryDataTypeSemanticSegmentationGlassesMatte,
                kCGImageAuxiliaryDataTypeSemanticSegmentationSkyMatte,
            ]
            if #available(iOS 18, macOS 15, *) { kinds.append(kCGImageAuxiliaryDataTypeISOGainMap) }
            return kinds
        }

        /// What the system itself notes of them.
        private static let ownNames = [
            "HDRGainMap:", "HDRToneMap:", "hdrgm:", "apdi:", "depthData:", "depthBlurEffect:", "portraitEffectsMatte:",
            "semanticSegmentationMatte:", "iio:", "tiff:Orientation",
        ]

        private func hasForeignWords(beside number: Int, _ kind: CFString) -> Bool {
            let map = CGImageSourceCopyAuxiliaryDataInfoAtIndex(source, number, kind) as? [CFString: Any]
            guard let tags = map?[kCGImageAuxiliaryDataInfoMetadata] else { return false }
            var isForeign = false
            // The system gives nothing else under this key.
            CGImageMetadataEnumerateTagsUsingBlock(tags as! CGImageMetadata, nil, nil) { path, _ in
                isForeign = !Self.ownNames.contains { (path as String).hasPrefix($0) }
                return !isForeign
            }
            return isForeign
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

        struct New {
            let file: Data
            /// As it is shown.
            let shown: (width: Int, height: Int)
            /// What has to be written into the file.
            let notes: PictureNotes
        }

        /// A new file of the pixels alone, with their colours: PNG if something in it is clear, else JPEG. Smaller than
        /// the old one if that would take more than `most` bytes of memory. Nil: the system cannot do it.
        func compressed(within most: Int) -> New? {
            guard let (image, turn) = image(Self.side(width, height, isDeep: isDeep, within: most)) else { return nil }
            let notes = PictureNotes(turn: turn, date: notes.date)
            let sides = notes.shown(image.width, image.height)
            // As wide for its height as it was, but for a part of a dot.
            guard abs(sides.width * shown.height - sides.height * shown.width) <= 2 * max(width, height) else {
                return nil
            }
            let file = Self.written(hasAlpha ? "public.png" : "public.jpeg") {
                let quality = [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary
                CGImageDestinationAddImage($0, image, quality)
                return CGImageDestinationFinalize($0)
            }
            return file.map { New(file: $0, shown: sides, notes: notes) }
        }

        /// The pixels, no side longer than `side`, and how they have to be turned still. The whole picture never lies
        /// in memory for a smaller one.
        private func image(_ side: Int) -> (CGImage, turn: Int)? {
            var options: [CFString: Any] = [kCGImageSourceShouldCacheImmediately: true]
            guard number == 0 else {
                // The system makes a later picture of a file upright only as small as the first one is.
                let longest = max(width, height)
                options[kCGImageSourceSubsampleFactor] = [1, 2, 4].first { longest <= side * $0 } ?? 8
                return CGImageSourceCreateImageAtIndex(source, number, options as CFDictionary).map { ($0, notes.turn) }
            }
            options[kCGImageSourceCreateThumbnailFromImageAlways] = true
            options[kCGImageSourceCreateThumbnailWithTransform] = true
            options[kCGImageSourceThumbnailMaxPixelSize] = side
            guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
                max(image.width, image.height) == side
            else { return nil }
            return (image, 1)
        }

        /// The longest side that is made of a picture with these sides: the whole one, or the largest of a few that
        /// takes no more than `most` bytes, or the smallest of them. The numbers are measured, not promised.
        static func side(_ width: Int, _ height: Int, isDeep: Bool, within most: Int) -> Int {
            let longest = max(width, height)
            let pixels = Double(width) * Double(height)
            guard pixels * (isDeep ? 23 : 12) > Double(most) else { return longest }
            let smaller = [4096, 3072, 2048, 1024, 512].filter { $0 < longest }
            // The system reads a picture at a half, a quarter… of its size first, up to twice as large as is asked for.
            let fitting = smaller.first { side in
                let share = Double(side) / Double(longest)
                let made = pixels * share * share
                return (isDeep ? 80_000_000 + 48 * made : 16_000_000 + 36 * made) <= Double(most)
            }
            return fitting ?? smaller.last ?? longest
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
