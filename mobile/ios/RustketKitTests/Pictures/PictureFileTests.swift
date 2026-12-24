import Foundation
import XCTest

@testable import RustketKit

/// What is left of a picture's file before a decoder sees it. The files are made here, a few bytes each.
final class PictureFileTests: XCTestCase {
    private let large = 10_000

    /// Cut off anywhere or with a byte changed, and as a part of other bytes: never the end of the app.
    private func checkBroken(_ file: Data, _ what: String, mayBeCut: Bool = false, line: UInt = #line) {
        XCTAssertNotNil(PictureFile(file), what, line: line)
        for length in 0..<file.count {
            let cut = PictureFile(file.prefix(length))
            if !mayBeCut { XCTAssertNil(cut, "\(what), \(length) bytes", line: line) }
        }
        for at in file.indices {
            for value in [0, 0x7F, 0x80, 0xFF] as [UInt8] {
                var changed = file
                changed[at] = value
                _ = PictureFile(changed)
            }
        }
        let within = (Data(repeating: 1, count: 7) + file).dropFirst(7)
        XCTAssertEqual(PictureFile(within)?.bytes, PictureFile(file)?.bytes, what, line: line)
    }

    func testOnlyFourKindsAreTaken() {
        let others: [(String, Data)] = [
            ("empty", Data()), ("text", Data("not found".utf8)), ("SVG", Data("<svg/>".utf8)),
            ("PDF", Data("%PDF-1.7".utf8)), ("TIFF", Data("II*\0".utf8)), ("BMP", Data("BM1234".utf8)),
            ("ICO", Data([0, 0, 1, 0, 1, 0])), ("HEIC", join(bytes(0, 0, 0, 16), text("ftypheic"), bytes(0, 0, 0, 0))),
            ("RIFF without WebP", Data("RIFF\u{4}\0\0\0WAVE".utf8)),
        ]
        for (what, file) in others { XCTAssertNil(PictureFile(file), what) }
    }

    func testNoSideIsTooLong() throws {
        let file = try XCTUnwrap(PictureFile(PNG.file(PNG.head(), PNG.pixels)))
        for (width, height, fits) in [
            (1, 1, true), (large, large, true), (large + 1, 1, false), (1, large + 1, false), (0, 1, false),
            (1, -1, false),
        ] {
            XCTAssertEqual(file.fits(width: width, height: height), fits, "\(width) x \(height)")
        }
    }

    // PNG

    private enum PNG {
        static let pixels = part("IDAT", Data([1, 2, 3]))

        static func part(_ name: String, _ body: Data = Data()) -> Data {
            join(big(body.count, 4), text(name), body, bytes(9, 9, 9, 9))
        }

        static func head(depth: UInt8 = 8, colour: UInt8 = 6, interlaced: UInt8 = 0) -> Data {
            part("IHDR", join(big(20, 4), big(20, 4), bytes(depth, colour, 0, 0, interlaced)))
        }

        static func file(_ parts: Data...) -> Data {
            join(bytes(0x89), text("PNG\r\n\u{1A}\n"), join(parts), part("IEND"))
        }
    }

    func testAPNGKeepsWhatItsPixelsNeed() {
        let gamma = PNG.part("gAMA", Data([1, 2, 3, 4]))
        let palette = PNG.part("PLTE", Data([1, 2, 3]))
        let clear = PNG.part("tRNS", Data([1]))
        let names = ["tEXt", "zTXt", "iTXt", "eXIf", "iCCP", "acTL", "fcTL", "tIME", "none"]
        let others = join(names.map { PNG.part($0, Data(repeating: 7, count: 300)) })
        let file = PNG.file(
            PNG.head(), others, gamma, palette, palette, clear, PNG.pixels, PNG.pixels, PNG.part("fdAT"), others)
        let kept = PNG.file(PNG.head(), gamma, palette, clear, PNG.pixels, PNG.pixels)
        XCTAssertEqual(PictureFile(join(file, text("behind")))?.bytes, kept)
        XCTAssertEqual(PictureFile(file)?.kind, .png)
        checkBroken(PNG.file(PNG.head(), gamma, PNG.pixels), "PNG")
    }

    func testAPNGOfAnotherOrderIsNone() {
        XCTAssertNil(PictureFile(PNG.file(PNG.head())), "no pixels")
        XCTAssertNil(PictureFile(PNG.file(PNG.pixels, PNG.head())), "the head behind")
        XCTAssertNil(PictureFile(PNG.file(PNG.head(), PNG.head(depth: 16), PNG.pixels)), "two heads")
        let long = join(big(Int(Int32.max), 4), text("tEXt"))
        XCTAssertNil(PictureFile(PNG.file(PNG.head(), long, PNG.pixels)), "a part longer than the file")
    }

    func testThePNGsThatAreUnpackedWhole() {
        let cases: [(depth: UInt8, colour: UInt8, interlaced: UInt8, bytes: Int)] = [
            (8, 6, 0, 0), (16, 6, 0, 0), (8, 2, 0, 0), (8, 0, 0, 0), (1, 0, 0, 2), (4, 0, 0, 2), (8, 3, 0, 4),
            (1, 3, 0, 4),
            (8, 6, 1, 4), (8, 0, 1, 4), (16, 6, 1, 8), (16, 0, 1, 8),
        ]
        for (depth, colour, interlaced, bytes) in cases {
            let file = PNG.file(PNG.head(depth: depth, colour: colour, interlaced: interlaced), PNG.pixels)
            XCTAssertEqual(PictureFile(file)?.bytesPerPixel, bytes, "\(depth) \(colour) \(interlaced)")
        }
    }

    func testAPictureThatIsUnpackedWholeIsNotTooLarge() {
        for (bytes, side) in [(4, 5000), (8, 3535), (381, 512)] {
            let file = PictureFile(kind: .png, bytes: Data(), bytesPerPixel: bytes)
            XCTAssertTrue(file.fits(width: side, height: side), "\(bytes)")
            XCTAssertFalse(file.fits(width: side + 1, height: side + 1), "\(bytes)")
            XCTAssertFalse(file.fits(width: large, height: large), "\(bytes)")
        }
    }

    // JPEG

    private enum JPEG {
        static let start = Data([0xFF, 0xD8])
        static let end = Data([0xFF, 0xD9])
        static let tables = join(part(0xDB, bytes(1, 2)), part(0xC2, bytes(3, 4)), part(0xC4, bytes(5)))
        /// With a byte that is no marker and a restart.
        static let scan = join(part(0xDA, bytes(1)), bytes(5, 0xFF, 0, 6, 0xFF, 0xD3, 7))
        static let notes = part(0xE1, Data("Exif\0\0MM".utf8))

        static func part(_ marker: UInt8, _ body: Data) -> Data {
            join(bytes(0xFF, marker), big(body.count + 2, 2), body)
        }

        static func colours(_ part: UInt8, of all: UInt8) -> Data {
            self.part(0xE2, join(text("ICC_PROFILE\0"), bytes(part, all, 8)))
        }
    }

    func testAJPEGKeepsItsPixelsColoursAndTurn() {
        let others = join(
            JPEG.part(0xE1, text("http://ns.adobe.com/xap/1.0/\0<x/>")),
            JPEG.part(0xE1, text("http://ns.adobe.com/xmp/extension/\0")), JPEG.colours(1, of: 2),
            JPEG.colours(2, of: 2), JPEG.part(0xE2, text("MPF\0")), JPEG.part(0xED, text("Photoshop")),
            JPEG.part(0xFE, text("a comment")), JPEG.part(0xFE, Data()))
        let head = JPEG.part(0xE0, text("JFIF\0"))
        let adobe = JPEG.part(0xEE, text("Adobe"))
        let file = join(
            JPEG.start, head, others, JPEG.notes, JPEG.notes, JPEG.colours(1, of: 1), adobe, JPEG.tables, others,
            JPEG.scan, others, JPEG.scan, JPEG.end, text("another picture"))
        let kept = join(
            JPEG.start, head, JPEG.notes, JPEG.colours(1, of: 1), adobe, JPEG.tables, JPEG.scan, JPEG.scan, JPEG.end)
        XCTAssertEqual(PictureFile(file)?.bytes, kept)
        XCTAssertEqual(PictureFile(file)?.kind, .jpeg)
        XCTAssertEqual(PictureFile(file)?.bytesPerPixel, 0)
        checkBroken(join(JPEG.start, JPEG.notes, JPEG.tables, JPEG.scan, JPEG.end), "JPEG", mayBeCut: true)
    }

    func testAJPEGThatEndsWithinItsPixelsIsShownAsFarAsItGoes() {
        let file = join(JPEG.start, JPEG.tables, JPEG.scan)
        XCTAssertEqual(PictureFile(file)?.bytes, file)
        XCTAssertNil(PictureFile(join(JPEG.start, JPEG.tables)))
        XCTAssertNil(PictureFile(join(JPEG.start, JPEG.tables, JPEG.end)))
    }

    func testAJPEGOfManyPassesOrAnotherKindIsNone() {
        func file(_ scans: Int) -> Data {
            join(JPEG.start, JPEG.tables, join(Array(repeating: JPEG.scan, count: scans)), JPEG.end)
        }
        XCTAssertNotNil(PictureFile(file(100)))
        XCTAssertNil(PictureFile(file(101)))
        for marker in [0xC3, 0xC5, 0xC9, 0xCC, 0xDC] as [UInt8] {
            let other = join(JPEG.start, JPEG.tables, JPEG.part(marker, bytes(1)), JPEG.scan, JPEG.end)
            XCTAssertNil(PictureFile(other), "\(marker)")
        }
    }

    // GIF

    func testAGIFIsItsFirstFrame() {
        let palette = Data(repeating: 3, count: 12)
        let words = join(bytes(0x21, 0xFF, 2, 1, 1, 200), Data(repeating: 4, count: 200), bytes(0))
        let control = bytes(0x21, 0xF9, 4, 1, 0, 0, 0, 0)
        let pixels = bytes(8, 3, 1, 2, 3, 1, 9, 0)
        let end = bytes(0x3B)
        func frame(x: UInt8, _ flags: UInt8, _ own: Data = Data()) -> Data {
            join(bytes(0x2C, x, 0, x, 0, 5, 1, 6, 0, flags), own, pixels)
        }
        func screen(_ size: Data, _ background: UInt8) -> Data {
            join(text("GIF89a"), size, bytes(0x81, background, 0), palette)
        }
        let own = Data(repeating: 6, count: 6)
        let small = screen(bytes(5, 1, 6, 0), 0)
        let file = join(
            screen(bytes(0xFF, 0xFF, 0xFF, 0xFF), 2), words, control, words, frame(x: 7, 0x80, own), control,
            frame(x: 0, 0), end)
        XCTAssertEqual(PictureFile(file)?.bytes, join(small, control, frame(x: 0, 0x80, own), end))
        XCTAssertEqual(PictureFile(file)?.kind, .gif)
        XCTAssertEqual(PictureFile(file)?.bytesPerPixel, 8)
        checkBroken(join(small, frame(x: 0, 0)), "GIF")
        XCTAssertNil(PictureFile(join(small, control, end)), "no frame")
        for (blocks, isTaken) in [(8000, true), (8300, false)] {
            let codes = join(Array(repeating: join(bytes(255), Data(repeating: 0, count: 255)), count: blocks))
            let long = join(small, bytes(0x2C, 0, 0, 0, 0, 5, 1, 6, 0, 0, 8), codes, bytes(0), end)
            XCTAssertEqual(PictureFile(long) != nil, isTaken, "\(blocks) blocks")
        }
    }

    // WebP

    private func webP(_ parts: Data...) -> Data {
        let body = join(text("WEBP"), join(parts))
        return join(text("RIFF"), little(body.count, 4), body)
    }

    private func part(_ name: String, _ body: Data) -> Data {
        join(text(name), little(body.count, 4), body, Data(repeating: 0, count: body.count % 2))
    }

    func testAWebPIsOnePictureWithoutTexts() {
        let exact = part("VP8L", Data([0x2F, 1, 2]))
        let lossy = part("VP8 ", Data([0, 0, 0, 0x9D, 1, 0x2A, 0x2C, 0x41, 0xC8, 0, 5, 5]))
        let alpha = part("ALPH", Data([4, 2, 3]))
        let packed = part("ALPH", Data([5, 2, 3]))
        let head = part("VP8X", Data([0xFF, 0, 0, 0, 1, 2, 3, 4, 5, 6]))
        let texts = join(part("XMP ", Data(repeating: 60, count: 99)), part("EXIF", bytes(1)), part("ICCP", bytes(1)))
        // 300 x 200, with alpha.
        let own = part("VP8X", Data([0x10, 0, 0, 0, 43, 1, 0, 199, 0, 0]))
        func frame(_ parts: Data) -> Data { part("ANMF", join(Data(repeating: 8, count: 16), parts)) }
        let moving = part("ANIM", Data(repeating: 0, count: 6))
        let cases: [(String, Data, Data, Int)] = [
            ("lossless", webP(head, texts, exact, texts), webP(exact), 381),
            ("lossy", webP(head, texts, lossy, texts), webP(lossy), 4),
            ("with alpha", webP(head, texts, alpha, lossy, texts), webP(own, alpha, lossy), 4),
            ("with packed alpha", webP(head, packed, lossy), webP(own, packed, lossy), 381),
            ("frames", webP(head, moving, frame(exact), frame(lossy)), webP(exact), 381),
            (
                "frames with alpha", webP(head, moving, frame(join(alpha, lossy)), frame(exact)),
                webP(own, alpha, lossy), 4
            ),
        ]
        for (what, file, kept, bytes) in cases {
            XCTAssertEqual(PictureFile(file)?.bytes, kept, what)
            XCTAssertEqual(PictureFile(file)?.kind, .webP, what)
            XCTAssertEqual(PictureFile(file)?.bytesPerPixel, bytes, what)
        }
        XCTAssertNil(PictureFile(webP(head, texts)), "no pixels")
        checkBroken(webP(head, alpha, lossy), "WebP", mayBeCut: true)
    }

    // The table

    func testTheRuleTableHolds() throws {
        let cases = try AvatarTable.read().pictures
        for shows in AvatarTable.Shows.allCases { XCTAssertTrue(cases.contains { $0.shows == shows }, "\(shows)") }
        XCTAssertEqual(Set(cases.map(\.name)).count, cases.count)
        for one in cases where one.shows != .either {
            let isShown = try PictureFile(file(one))?.fits(width: one.width, height: one.height) ?? false
            XCTAssertEqual(isShown, one.shows == .picture, one.name)
        }
    }

    /// As much of such a file as is read.
    private func file(_ one: AvatarTable.Picture) throws -> Data {
        switch one.kind {
        case .png:
            let colour: UInt8 =
                switch try XCTUnwrap(one.colour) {
                case .grey: 0
                case .rgb: 2
                case .palette: 3
                case .greyAlpha: 4
                case .rgba: 6
                }
            let head = try PNG.head(
                depth: UInt8(XCTUnwrap(one.bits)), colour: colour, interlaced: XCTUnwrap(one.interlaced) ? 1 : 0)
            return try PNG.file(head, PNG.part("zTXt", Data(count: XCTUnwrap(one.texts))), PNG.pixels)
        case .jpeg:
            let scans = try Array(repeating: JPEG.scan, count: XCTUnwrap(one.scans))
            return join(JPEG.start, JPEG.tables, join(scans), JPEG.end)
        case .gif:
            let block = join(bytes(255), Data(count: 255))
            let codes = try join(Array(repeating: block, count: XCTUnwrap(one.data) / block.count + 1))
            return join(
                text("GIF89a"), Data(count: 7), bytes(0x2C), Data(count: 4), little(one.width, 2),
                little(one.height, 2), bytes(0, 8), codes, bytes(0, 0x3B))
        case .webp:
            if try XCTUnwrap(one.lossless) { return webP(part("VP8L", bytes(0x2F))) }
            let pixels = part(
                "VP8 ", join(bytes(0, 0, 0, 0x9D, 1, 0x2A), little(one.width, 2), little(one.height, 2)))
            switch try XCTUnwrap(one.alpha) {
            case .none: return webP(pixels)
            case .plain: return webP(part("ALPH", bytes(0)), pixels)
            case .packed: return webP(part("ALPH", bytes(1)), pixels)
            }
        case .tiff: return text("II*\0")
        case .bmp: return text("BM")
        case .ico: return bytes(0, 0, 1, 0)
        case .heic: return join(bytes(0, 0, 0, 16), text("ftypheic"), Data(count: 4))
        case .avif: return join(bytes(0, 0, 0, 16), text("ftypavif"), Data(count: 4))
        case .other: return text("another")
        }
    }
}

/// `mobile/rules/avatar-pictures.json`.
private struct AvatarTable: Decodable {
    let pictures: [Picture]

    enum Shows: String, Decodable, CaseIterable { case picture, letter, either }

    struct Picture: Decodable {
        let name: String
        let kind: Kind
        let width, height: Int
        let bits: Int?
        let colour: Colour?
        let interlaced: Bool?
        let scans: Int?
        let lossless: Bool?
        let alpha: Alpha?
        let data, texts: Int?
        let shows: Shows

        enum Kind: String, Decodable { case png, jpeg, gif, webp, tiff, bmp, ico, heic, avif, other }
        enum Colour: String, Decodable { case grey, rgb, palette, greyAlpha, rgba }
        enum Alpha: String, Decodable { case none, plain, packed }

        private enum Member: String, CodingKey, CaseIterable {
            case name, kind, width, height, bits, colour, interlaced, scans, lossless, alpha, data, texts, shows
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            kind = try members.decode(Kind.self, forKey: .kind)
            width = try members.decode(Int.self, forKey: .width)
            height = try members.decode(Int.self, forKey: .height)
            bits = try members.decode(Int?.self, forKey: .bits)
            colour = try members.decode(Colour?.self, forKey: .colour)
            interlaced = try members.decode(Bool?.self, forKey: .interlaced)
            scans = try members.decode(Int?.self, forKey: .scans)
            lossless = try members.decode(Bool?.self, forKey: .lossless)
            alpha = try members.decode(Alpha?.self, forKey: .alpha)
            data = try members.decode(Int?.self, forKey: .data)
            texts = try members.decode(Int?.self, forKey: .texts)
            shows = try members.decode(Shows.self, forKey: .shows)
        }
    }

    private enum Member: String, CodingKey, CaseIterable { case pictures }

    init(from decoder: Decoder) throws {
        pictures = try decoder.members(Member.self).decode([Picture].self, forKey: .pictures)
    }

    static func read() throws -> AvatarTable {
        // <repo>/mobile/ios/RustketKitTests/Pictures/PictureFileTests.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: PictureFileTests.self)
        return try JSONDecoder().decode(
            AvatarTable.self, from: Data(contentsOf: folder.appendingPathComponent("avatar-pictures.json")))
    }
}

/// The highest byte first.
private func big(_ value: Int, _ count: Int) -> Data { Data(little(value, count).reversed()) }

private func little(_ value: Int, _ count: Int) -> Data {
    Data((0..<count).map { UInt8(truncatingIfNeeded: value >> (8 * $0)) })
}

private func join(_ parts: Data...) -> Data { join(parts) }

private func join(_ parts: [Data]) -> Data { Data(parts.joined()) }

private func bytes(_ values: UInt8...) -> Data { Data(values) }

private func text(_ words: String) -> Data { Data(words.utf8) }
