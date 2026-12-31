import Foundation

/// The parts that the tests make pictures of, byte by byte.
enum PictureParts {
    /// Stands for a place, wherever a part can have one.
    static let here = Data("HERE".utf8)

    static func join(_ parts: [Data]) -> Data { Data(parts.joined()) }
    static func join(_ parts: Data...) -> Data { join(parts) }

    static func big(_ value: Int, _ count: Int) -> Data { Data(little(value, count).reversed()) }
    static func little(_ value: Int, _ count: Int) -> Data {
        var data = Data()
        for place in 0..<count { data.append(UInt8(truncatingIfNeeded: value >> (8 * place))) }
        return data
    }

    // JPEG

    static func segment(_ mark: UInt8, _ body: Data = Data()) -> Data {
        join(Data([0xFF, mark]), big(body.count + 2, 2), body)
    }

    static let start = Data([0xFF, 0xD8])
    static let end = Data([0xFF, 0xD9])
    static let jfif = segment(0xE0, Data("JFIF\0".utf8) + Data([1, 1, 0, 0, 1, 0, 1, 0, 0]))
    static let table = segment(0xDB, Data([0]) + Data(repeating: 1, count: 64))
    /// One code of one bit in each: a block of one grey takes two bits.
    static let codes = segment(0xC4, code(0x00) + code(0x10))
    private static func code(_ kind: UInt8) -> Data { Data([kind, 1]) + Data(count: 15) + Data([0]) }
    static func frame(width: Int = 16, height: Int = 8, mark: UInt8 = 0xC0) -> Data {
        segment(mark, join(Data([8]), big(height, 2), big(width, 2), Data([1, 1, 0x11, 0])))
    }
    static let scan = segment(0xDA, Data([1, 1, 0, 0, 63, 0]))
    /// Two blocks with a mark to start again after each.
    static let pixels = join(segment(0xDD, Data([0, 1])), scan, Data([0x3F, 0xFF, 0xD0, 0x3F]))
    static let body = join(table, codes, frame(), pixels)

    /// A picture of 16 × 8 grey dots that every decoder reads.
    static func jpeg(_ parts: Data...) -> Data { join(start, join(parts), body, end) }

    static func exif(_ tiff: Data) -> Data { segment(0xE1, Data("Exif\0\0".utf8) + tiff) }
    static func xmp(_ text: String) -> Data {
        segment(0xE1, Data("http://ns.adobe.com/xap/1.0/\0".utf8) + Data(text.utf8))
    }

    // PNG

    static func chunk(_ name: String, _ body: Data = Data()) -> Data {
        let named = Data(name.utf8) + body
        return join(big(body.count, 4), named, big(Int(sum(named)), 4))
    }

    private static func sum(_ data: Data) -> UInt32 {
        var sum = UInt32.max
        for byte in data {
            sum ^= UInt32(byte)
            for _ in 0..<8 { sum = sum & 1 == 0 ? sum >> 1 : sum >> 1 ^ 0xEDB8_8320 }
        }
        return ~sum
    }

    static func png(_ parts: Data...) -> Data {
        join(Data([0x89]), Data("PNG\r\n\u{1A}\n".utf8), chunk("IHDR", Data(count: 13)), join(parts))
    }

    // GIF

    static func gif(_ parts: Data...) -> Data {
        join(Data("GIF89a".utf8), Data([2, 0, 2, 0, 0x80, 0, 0]), Data(count: 6), join(parts))
    }
    static let control = Data([0x21, 0xF9, 4, 0, 5, 0, 0, 0])
    static let gifFrame = control + Data([0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0, 2, 2, 0x4C, 1, 0])
    static let gifEnd = Data([0x3B])
    static func own(_ name: String, _ body: Data) -> Data {
        join(Data([0x21, 0xFF, UInt8(name.utf8.count)]), Data(name.utf8), body, Data([0]))
    }

    // WebP

    static func part(_ name: String, _ body: Data) -> Data {
        join(Data(name.utf8), little(body.count, 4), body, Data(count: body.count % 2))
    }
    static func webP(_ parts: Data...) -> Data {
        let body = Data("WEBP".utf8) + join(parts)
        return join(Data("RIFF".utf8), little(body.count, 4), body)
    }
    static func webPHead(_ flags: UInt8) -> Data { part("VP8X", Data([flags, 0, 0, 0, 1, 0, 0, 1, 0, 0])) }

    // Exif with a place

    /// 38° 43′ as Exif writes it.
    static let degrees = join(big(38, 4), big(1, 4), big(43, 4), big(1, 4), big(0, 4), big(1, 4))

    static func placedExif(turn: Int = 1) -> Data {
        func entry(_ tag: Int, _ type: Int, _ count: Int, _ value: Data) -> Data {
            join(big(tag, 2), big(type, 2), big(count, 4), value)
        }
        let places = 8 + 2 + 2 * 12 + 4
        let values = places + 2 + 4 * 12 + 4
        return join(
            Data("MM\0*".utf8), big(8, 4), big(2, 2), entry(0x0112, 3, 1, big(turn << 16, 4)),
            entry(0x8825, 4, 1, big(places, 4)), big(0, 4), big(4, 2), entry(1, 2, 2, Data("N\0\0\0".utf8)),
            entry(2, 5, 3, big(values, 4)), entry(3, 2, 2, Data("W\0\0\0".utf8)), entry(4, 5, 3, big(values, 4)),
            big(0, 4), degrees)
    }

    static func placedXMP(turn: Int? = nil, more: String = "") -> String {
        let turned = turn.map { " tiff:Orientation=\"\($0)\"" } ?? ""
        return
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">"
            + "<rdf:Description rdf:about=\"\" xmlns:exif=\"http://ns.adobe.com/exif/1.0/\""
            + " xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\" xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\""
            + "\(turned) exif:GPSLatitude=\"38,43.2N\" exif:GPSLongitude=\"9,8.4W\" photoshop:City=\"Lisbon\"\(more)/>"
            + "</rdf:RDF></x:xmpmeta>"
    }

    /// What of these is in a file: numbers, so that a failure tells nothing else.
    static let planted: [Data] =
        [here, degrees] + ["Lisbon", "38,43.2N", "+38.72", "GPSL"].map { Data($0.utf8) }
    static func left(in file: Data) -> [Int] { planted.indices.filter { file.range(of: planted[$0]) != nil } }
}
