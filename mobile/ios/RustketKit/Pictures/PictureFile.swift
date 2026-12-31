import Foundation

/// A picture's file, cut down to what its pixels need. What it would cost the system's decoder does not show in
/// its length: a file that is not understood here never reaches it.
public struct PictureFile: Unprinted {
    public enum Kind: Sendable {
        case png, jpeg, gif, webP
    }

    public let kind: Kind
    public let bytes: Data
    /// The memory that the decoder takes for each pixel of the whole picture; 0: it makes it small while it reads.
    let bytesPerPixel: Int

    /// The most memory for one whole picture.
    static let mostMemory = 100_000_000
    /// Nothing larger is decoded, whatever its kind.
    static let mostPixels = 10_000
    /// Of a WebP without loss, for each pixel: its tables can take a hundred times its pixels, so 512 a side are most.
    static let exactWebP = mostMemory / (512 * 512)
    /// Of one frame of a GIF, in bytes: its codes can be many for few pixels, and each costs its time.
    static let mostGIF = 2 << 20
    /// Of all packed texts and the colour profile of a PNG that moves, in bytes: the system unpacks them again for each
    /// frame, a second or so for each million. A still is decoded without them.
    static let mostPacked = 256 << 10

    /// Nil: no kind that is shown, broken, or made to cost too much.
    public init?(_ file: Data) {
        let start = Cursor(file)
        guard let made = Self.png(start) ?? Self.jpeg(start) ?? Self.gif(start) ?? Self.webP(start) else { return nil }
        self = made
    }

    init(kind: Kind, bytes: Data, bytesPerPixel: Int) {
        self.kind = kind
        self.bytes = bytes
        self.bytesPerPixel = bytesPerPixel
    }

    /// Whether a picture of this size may be decoded.
    public func fits(width: Int, height: Int) -> Bool { Self.fits(width, height, bytesPerPixel) }

    static func fits(_ width: Int, _ height: Int, _ bytesPerPixel: Int) -> Bool {
        let sides = 1...mostPixels
        return sides.contains(width) && sides.contains(height) && width * height * bytesPerPixel <= mostMemory
    }

    /// How an "ALPH" of a WebP begins: whether its alpha is packed, as a picture without loss.
    static func isPacked(alpha how: UInt8) -> Bool { how & 3 != 0 }
}

/// Reads a file from its start to its end. Nil from any of its functions: the file ends before.
struct Cursor {
    private let data: Data
    private(set) var at: Int

    init(_ data: Data) {
        self.data = data
        at = data.startIndex
    }

    var left: Int { data.endIndex - at }

    mutating func take(_ count: Int) -> Data? {
        guard count >= 0, count <= left else { return nil }
        defer { at += count }
        return data[at..<at + count]
    }

    mutating func skip(_ count: Int) -> Bool { take(count) != nil }

    mutating func byte() -> Int? {
        guard left > 0 else { return nil }
        defer { at += 1 }
        return Int(data[at])
    }

    /// The highest byte first.
    mutating func big(_ count: Int) -> Int? {
        take(count)?.reduce(0) { $0 << 8 | Int($1) }
    }

    mutating func little(_ count: Int) -> Int? {
        take(count)?.reversed().reduce(0) { $0 << 8 | Int($1) }
    }

    mutating func has(_ text: String) -> Bool {
        guard data[at...].starts(with: text.utf8) else { return false }
        at += text.utf8.count
        return true
    }

    mutating func name() -> String? {
        take(4).map { String(decoding: $0, as: UTF8.self) }
    }

    /// Up to the next byte of this value, or the end.
    mutating func skip(to value: UInt8) {
        at = data[at...].firstIndex(of: value) ?? data.endIndex
    }

    func since(_ start: Int) -> Data { data[start..<at] }
}

extension Data {
    fileprivate mutating func append(little value: Int, count: Int) {
        for byte in 0..<count { append(UInt8(truncatingIfNeeded: value >> (8 * byte))) }
    }
}

// PNG

extension PictureFile {
    /// Without its texts, its other frames and its colour profile, whose size shows only when it is unpacked.
    private static func png(_ start: Cursor) -> PictureFile? {
        var file = start
        guard file.byte() == 0x89, file.has("PNG\r\n\u{1A}\n") else { return nil }
        var kept = file.since(start.at)
        var seen: Set<String> = []
        var bytesPerPixel = 0
        while true {
            let begin = file.at
            guard let length = file.big(4), let name = file.name(), let body = file.take(length), file.skip(4) else {
                return nil
            }
            guard seen.isEmpty == (name == "IHDR") else { return nil }
            switch name {
            case "IHDR":
                var head = Cursor(body)
                guard length == 13, head.skip(8), let depth = head.byte(), let colour = head.byte(), head.skip(2),
                    let interlaced = head.byte()
                else { return nil }
                // Most are read row by row, unless they are interlaced.
                switch (interlaced != 0, colour) {
                case (true, _): bytesPerPixel = depth == 16 ? 8 : 4
                case (false, 3): bytesPerPixel = 4
                case (false, _): bytesPerPixel = depth < 8 ? 2 : 0
                }
            case "IDAT": break
            case "PLTE", "tRNS", "gAMA", "cHRM", "sRGB":
                guard !seen.contains(name) else { continue }
            case "IEND":
                kept += file.since(begin)
                return seen.contains("IDAT") ? PictureFile(kind: .png, bytes: kept, bytesPerPixel: bytesPerPixel) : nil
            default: continue
            }
            seen.insert(name)
            kept += file.since(begin)
        }
    }
}

// JPEG

extension PictureFile {
    /// More passes over the picture than any program writes cost their time each.
    private static var mostScans: Int { 100 }

    /// Without its texts; the notes of the camera stay, they say how it is turned.
    private static func jpeg(_ start: Cursor) -> PictureFile? {
        var file = start
        guard file.big(2) == 0xFFD8 else { return nil }
        var kept = file.since(start.at)
        var scans = 0
        var hasNotes = false
        while true {
            file.skip(to: 0xFF)
            let begin = file.at
            guard file.skip(1), var marker = file.byte() else { return nil }
            while marker == 0xFF {
                guard let next = file.byte() else { return nil }
                marker = next
            }
            if marker == 0xD9 {
                kept.append(contentsOf: [0xFF, 0xD9])
                return scans > 0 ? PictureFile(kind: .jpeg, bytes: kept, bytesPerPixel: 0) : nil
            }
            guard let length = file.big(2), var body = file.take(length - 2).map(Cursor.init) else { return nil }
            var keeps = false
            switch marker {
            // The tables, and the sizes of the two kinds that phones and browsers write.
            case 0xC0, 0xC1, 0xC2, 0xC4, 0xDB, 0xDD, 0xE0, 0xEE: keeps = true
            case 0xE1:
                keeps = !hasNotes && body.has("Exif\0\0")
                hasNotes = hasNotes || keeps
            // A colour profile in one part: a large one can cost seconds.
            case 0xE2: keeps = body.has("ICC_PROFILE\0\u{1}\u{1}")
            case 0xDA:
                scans += 1
                guard scans <= mostScans else { return nil }
                skipScan(&file)
                // Cut off: what is there is shown.
                if file.left == 0 {
                    kept += file.since(begin)
                    return PictureFile(kind: .jpeg, bytes: kept, bytesPerPixel: 0)
                }
                keeps = true
            case 0xE3...0xEF, 0xFE: break
            default: return nil
            }
            if keeps { kept += file.since(begin) }
        }
    }

    /// Up to the next marker that is not a part of the pixels.
    private static func skipScan(_ file: inout Cursor) {
        while true {
            file.skip(to: 0xFF)
            var next = file
            guard next.skip(1), let marker = next.byte() else {
                _ = file.skip(file.left)
                return
            }
            guard marker == 0 || (0xD0...0xD7).contains(marker) else { return }
            file = next
        }
    }
}

// GIF

extension PictureFile {
    /// Its first frame, as a picture of its own.
    private static func gif(_ start: Cursor) -> PictureFile? {
        var file = start
        guard file.has("GIF87a") || file.has("GIF89a"), file.skip(4), let flags = file.byte(), file.skip(2) else {
            return nil
        }
        let palette = file.at
        guard file.skip(paletteSize(flags)) else { return nil }
        let colours = file.since(palette)
        var control = Data()
        while true {
            let begin = file.at
            switch file.byte() {
            case 0x21:
                guard let label = file.byte(), skipBlocks(&file) else { return nil }
                if label == 0xF9 { control = file.since(begin) }
            case 0x2C:
                guard file.skip(4), let width = file.little(2), let height = file.little(2),
                    let own = file.byte()
                else { return nil }
                let pixels = file.at
                guard file.skip(paletteSize(own)), file.skip(1), skipBlocks(&file) else { return nil }
                var kept = Data("GIF89a".utf8)
                kept.append(little: width, count: 2)
                kept.append(little: height, count: 2)
                kept.append(contentsOf: [UInt8(flags), 0, 0])
                // Not `colours + control`: Foundation on Linux traps when it adds to an empty slice.
                kept += colours
                kept += control
                kept.append(contentsOf: [0x2C, 0, 0, 0, 0])
                kept.append(little: width, count: 2)
                kept.append(little: height, count: 2)
                kept.append(UInt8(own))
                kept += file.since(pixels)
                kept.append(0x3B)
                return kept.count <= mostGIF ? PictureFile(kind: .gif, bytes: kept, bytesPerPixel: 8) : nil
            default: return nil
            }
        }
    }

    private static func paletteSize(_ flags: Int) -> Int { flags & 0x80 == 0 ? 0 : 3 << (flags & 7 + 1) }

    private static func skipBlocks(_ file: inout Cursor) -> Bool {
        while let length = file.byte(), file.skip(length) {
            if length == 0 { return true }
        }
        return false
    }
}

// WebP

extension PictureFile {
    /// The picture or the first frame alone, without texts and colour profile.
    private static func webP(_ start: Cursor) -> PictureFile? {
        var file = start
        guard file.has("RIFF"), let length = file.little(4), let body = file.take(min(length, file.left)) else {
            return nil
        }
        file = Cursor(body)
        guard file.has("WEBP") else { return nil }
        var alpha = Data()
        while let name = file.name(), let length = file.little(4) {
            let body = file.take(min(length, file.left)) ?? Data()
            _ = file.skip(length & 1)
            switch name {
            case "ANMF":
                // Its frame has the same parts behind 16 bytes of its own.
                var frame = Cursor(body)
                guard frame.skip(16) else { return nil }
                file = frame
            case "ALPH": alpha = body
            case "VP8L": return webP([("VP8L", body)], bytesPerPixel: exactWebP)
            case "VP8 ":
                guard let how = alpha.first else { return webP([("VP8 ", body)], bytesPerPixel: 4) }
                // The size stands behind the start of a whole picture.
                var picture = Cursor(body)
                guard picture.skip(3), picture.big(3) == 0x9D012A, let width = picture.little(2),
                    let height = picture.little(2), width & 0x3FFF > 0, height & 0x3FFF > 0
                else { return nil }
                var head = Data([0x10, 0, 0, 0])
                head.append(little: width & 0x3FFF - 1, count: 3)
                head.append(little: height & 0x3FFF - 1, count: 3)
                return webP(
                    [("VP8X", head), ("ALPH", alpha), ("VP8 ", body)],
                    bytesPerPixel: isPacked(alpha: how) ? exactWebP : 4)
            default: break
            }
        }
        return nil
    }

    private static func webP(_ parts: [(name: String, body: Data)], bytesPerPixel: Int) -> PictureFile {
        var kept = Data("WEBP".utf8)
        for part in parts {
            kept += Data(part.name.utf8)
            kept.append(little: part.body.count, count: 4)
            kept += part.body
            if part.body.count % 2 == 1 { kept.append(0) }
        }
        var head = Data("RIFF".utf8)
        head.append(little: kept.count, count: 4)
        return PictureFile(kind: .webP, bytes: head + kept, bytesPerPixel: bytesPerPixel)
    }
}
