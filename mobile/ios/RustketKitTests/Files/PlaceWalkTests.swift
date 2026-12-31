import Foundation
import XCTest

@testable import RustketKit

private typealias P = PictureParts

/// PNG, GIF and WebP, a few bytes each.
final class PlaceWalkTests: XCTestCase {
    private let here = PictureParts.here
    private let upright = PictureNotes()
    private let turned = PictureNotes(turn: 6)

    private func walked(_ file: Data, _ notes: PictureNotes = PictureNotes(), line: UInt = #line) throws -> Data {
        let made = try XCTUnwrap(PlaceWalk(file, notes: notes), line: line).made()
        XCTAssertEqual(PlaceWalk(made)?.isChanged, false, "what is made is clean", line: line)
        return made
    }

    func testOtherFilesAreNotTaken() {
        for file in ["", "text", "<svg/>", "%PDF-1.7", "\u{89}PNG", "GIF89", "RIFF\u{4}\0\0\0WAVE"] {
            XCTAssertNil(PlaceWalk(Data(file.utf8)), file)
        }
    }

    /// One of each kind with this Exif where our own stands.
    private func files(_ exif: Data?, twice: Bool = false) -> [Data] {
        let pixels = P.part("VP8L", Data([1, 2, 3, 4]))
        guard let exif else {
            return [
                P.jpeg(P.jfif), P.png(P.chunk("IDAT", Data([1])), P.chunk("IEND")), P.webP(P.webPHead(0), pixels),
            ]
        }
        func all(_ part: Data) -> Data { twice ? part + part : part }
        return [
            P.jpeg(P.jfif, all(P.exif(exif))),
            P.png(all(P.chunk("eXIf", exif)), P.chunk("IDAT", Data([1])), P.chunk("IEND")),
            P.webP(P.webPHead(0x08), pixels, all(P.part("EXIF", exif))),
        ]
    }

    func testAFileWithExactlyOurNotesStaysWhole() throws {
        let gif = P.gif(P.gifFrame, P.gifEnd)
        for file in files(turned.exif) + [gif] {
            let walk = try XCTUnwrap(PlaceWalk(file, notes: turned))
            XCTAssertFalse(walk.isChanged)
            XCTAssertEqual(walk.made(), file)
        }
        for file in files(nil) + [gif] {
            let walk = try XCTUnwrap(PlaceWalk(file, notes: upright))
            XCTAssertFalse(walk.isChanged)
            XCTAssertEqual(walk.made(), file)
        }
    }

    func testNotesThatTheFileDoesNotHaveAreWritten() throws {
        let other = PictureNotes(turn: 6, date: "2026:12:30 12:00:00")
        for (old, new) in zip(files(nil) + files(other.exif), files(turned.exif) + files(turned.exif)) {
            let walk = try XCTUnwrap(PlaceWalk(old, notes: turned))
            XCTAssertTrue(walk.isChanged)
            XCTAssertEqual(walk.made(), new)
        }
    }

    func testOurExifStandsThereOnce() throws {
        for (old, new) in zip(files(turned.exif, twice: true), files(turned.exif)) {
            XCTAssertEqual(PlaceWalk(old)?.isChanged, true, "who only reads it")
            XCTAssertEqual(try walked(old, turned), new)
        }
    }

    // The notes

    func testNotesAreWrittenAndKnownAgain() {
        XCTAssertNil(upright.exif)
        for turn in 1...8 {
            for date in [nil, "2026:12:30 12:00:00"] {
                let notes = PictureNotes(turn: turn, date: date)
                guard let exif = notes.exif else {
                    XCTAssertTrue(turn == 1 && date == nil)
                    continue
                }
                XCTAssertTrue(PictureNotes.isOwn(exif))
                XCTAssertTrue(PictureNotes.isOwn((here + exif).dropFirst(here.count)), "a part of other bytes")
                XCTAssertFalse(PictureNotes.isOwn(exif + [0]))
                for at in exif.indices {
                    var other = exif
                    other[at] = 0xFF
                    XCTAssertFalse(PictureNotes.isOwn(other), "byte \(at)")
                }
            }
        }
        XCTAssertFalse(PictureNotes.isOwn(P.placedExif()))
    }

    func testOnlyATurnAndADateAreNotes() {
        for turn in [Int.min, 0, 9, Int.max] { XCTAssertEqual(PictureNotes(turn: turn).turn, 1) }
        for date in ["", "Lisbon", "2026:12:30 12:00:0x", "2026-12-30 12:00:00", "2026:12:30 12:00:00Z"] {
            XCTAssertNil(PictureNotes(date: date).date)
        }
        XCTAssertEqual("\(PictureNotes(date: "2026:12:30 12:00:00"))", "PictureNotes")
    }

    // PNG

    func testPNGLosesPlaceBeforeAndBehindThePixels() throws {
        let size = P.chunk("pHYs", Data(count: 9))
        let pixels = P.chunk("IDAT", Data([1, 2]))
        let end = P.chunk("IEND")
        let clean = P.png(size, pixels, end)
        let parts: [(String, Data)] = [
            ("eXIf", here), ("iTXt", Data("XML:com.adobe.xmp\0\0\0\0\0HERE".utf8)),
            ("zTXt", Data("Raw profile type exif\0\0HERE".utf8)), ("tEXt", Data("exif:GPSLatitude\0HERE".utf8)),
            ("tEXt", Data("Title\0HERE".utf8)), ("tEXt", Data("Comment\0HERE".utf8)), ("caBX", here), ("iDOT", here),
            ("sPLT", here), ("gAMA", here + here), ("neWw", here),
        ]
        for (name, body) in parts {
            let place = P.chunk(name, body)
            for file in [
                P.png(place, size, pixels, end), P.png(size, pixels, place, place, end), clean + here,
            ] {
                XCTAssertEqual(PlaceWalk(file)?.isChanged, true, name)
                XCTAssertEqual(try walked(file), clean, name)
            }
        }
        checkBroken(P.png(P.chunk("eXIf", here), pixels, end), "PNG")
    }

    func testPNGKeepsItsMovementAndColours() throws {
        let file = P.png(
            P.chunk("iCCP", Data([1])), P.chunk("acTL", Data(count: 8)), P.chunk("fcTL", Data(count: 26)),
            P.chunk("IDAT", Data([1])), P.chunk("fcTL", Data(count: 26)), P.chunk("fdAT", Data([0, 0, 0, 1, 1])),
            P.chunk("IEND"))
        XCTAssertEqual(PlaceWalk(file)?.isChanged, false)
    }

    func testPNGGetsItsNotesBack() throws {
        let pixels = P.chunk("IDAT", Data([1]))
        let file = P.png(P.chunk("eXIf", here), pixels, P.chunk("IEND"))
        for turn in 2...8 {
            let notes = PictureNotes(turn: turn, date: "2026:12:30 12:00:00")
            let exif = try XCTUnwrap(notes.exif)
            XCTAssertEqual(try walked(file, notes), P.png(P.chunk("eXIf", exif), pixels, P.chunk("IEND")))
        }
        let whole = try walked(file, turned)
        let at = try XCTUnwrap(whole.range(of: try XCTUnwrap(turned.exif)))
        // The sum that zlib gives for these bytes.
        XCTAssertEqual(whole[at.upperBound..<at.upperBound + 4], P.big(0xD667_4B69, 4))
    }

    func testAPNGOfAnotherOrderIsNone() {
        let pixels = P.chunk("IDAT", Data([1]))
        XCTAssertNil(PlaceWalk(P.png(P.chunk("IEND"))), "no pixels")
        XCTAssertNil(PlaceWalk(P.png(P.chunk("IHDR", Data(count: 13)), pixels, P.chunk("IEND"))), "two heads")
        XCTAssertNil(PlaceWalk(P.png(pixels, P.chunk("IEND", here))), "words in the end")
    }

    // GIF

    func testGIFLosesItsWords() throws {
        let runs = P.own("NETSCAPE2.0", Data([3, 1, 0, 0]))
        let end = P.gifEnd
        let block = Data([4]) + here
        // The text stands there without lengths; the tail leads each reader to its end.
        let tail = Data([1]) + Data((0...255).reversed().map(UInt8.init))
        let xmp = P.own("XMP DataXMP", Data("<x>HERE</x>".utf8) + tail)
        let clean = P.gif(runs, P.gifFrame, P.gifFrame, end)
        let comment = P.join(Data([0x21, 0xFE]), block, Data([0]))
        let shown = P.join(Data([0x21, 0x01, 12]), Data(count: 12), block, Data([0]))
        let unknown = P.join(Data([0x21, 0x77]), block, Data([0]))
        let longControl = P.join(Data([0x21, 0xF9, 4, 0, 5, 0, 0]), block, Data([0]))
        for part in [
            xmp, comment, shown, unknown, longControl, P.own("MGKIPTC0000", block), P.own("NETSCAPE2.0", block),
        ] {
            for file in [
                P.gif(part, runs, P.gifFrame, P.gifFrame, end), P.gif(runs, P.gifFrame, part, P.gifFrame, end),
            ] {
                XCTAssertEqual(PlaceWalk(file)?.isChanged, true)
                XCTAssertEqual(try walked(file, turned), clean)
            }
        }
        XCTAssertEqual(try walked(clean + here), clean)
        let more = P.own("NETSCAPE2.0", Data([3, 1, 0, 0]) + block)
        XCTAssertEqual(try walked(P.gif(more, P.gifFrame, P.gifFrame, end)), clean, "how often it runs stays")
        XCTAssertNil(PlaceWalk(P.gif(end)), "no frame")
        checkBroken(P.gif(xmp, runs, P.gifFrame, end), "GIF")
    }

    func testGIFKeepsItsColours() throws {
        let file = P.gif(
            P.own("ICCRGBG1012", Data([2, 1, 2])), P.own("ANIMEXTS1.0", Data([3, 1, 2, 0])), P.gifFrame, P.gifEnd)
        XCTAssertEqual(PlaceWalk(file)?.isChanged, false)
    }

    // WebP

    func testWebPLosesExifAndXMP() throws {
        let pixels = P.part("VP8L", Data([1, 2, 3]))
        let colours = P.part("ICCP", Data([5]))
        let alpha = P.part("ALPH", Data([1]))
        let clean = P.webP(P.webPHead(0x30), colours, alpha, pixels)
        let file = P.webP(
            P.webPHead(0x3C), colours, alpha, pixels, P.part("EXIF", here), P.part("XMP ", here), P.part("what", here))
        XCTAssertEqual(try walked(file), clean)
        XCTAssertEqual(PlaceWalk(clean + here)?.isChanged, true, "behind the end")
        XCTAssertEqual(try walked(clean + here), clean)
        let long = P.webP(P.webPHead(0x30), colours, alpha, pixels, P.part("ANIM", Data(count: 6) + here))
        XCTAssertEqual(try walked(long), clean, "a part that is longer than it may be")
        XCTAssertEqual(try walked(P.webP(pixels, P.part("EXIF", here))), P.webP(pixels))
        for flags in [0x34, 0x38] as [UInt8] {
            XCTAssertEqual(try walked(P.webP(P.webPHead(flags), colours, alpha, pixels)), clean, "only the word of it")
        }
        checkBroken(file, "WebP")
    }

    func testWebPGetsItsNotesBack() throws {
        let pixels = P.part("VP8L", Data([1, 2, 3]))
        for turn in 2...8 {
            let notes = PictureNotes(turn: turn, date: "2026:12:30 12:00:00")
            let file = P.webP(P.webPHead(0x0C), P.part("EXIF", here), pixels, P.part("XMP ", here))
            let exif = P.part("EXIF", try XCTUnwrap(notes.exif))
            XCTAssertEqual(try walked(file, notes), P.webP(P.webPHead(0x08), pixels, exif))
            // The last part without the byte that fills it up.
            let odd = P.join(P.webPHead(0), pixels.dropLast())
            let bare = P.join(Data("RIFF".utf8), P.little(odd.count + 4, 4), Data("WEBP".utf8), odd)
            XCTAssertEqual(try walked(bare, notes), P.webP(P.webPHead(0x08), pixels, exif))
        }
    }

    func testWebPThatMovesHasOnlyPixelsInItsFrames() throws {
        let frame = P.part("ANMF", P.join(Data(count: 16), P.part("ALPH", Data([1])), P.part("VP8 ", Data([1, 2, 3]))))
        let file = P.webP(P.webPHead(0x02), P.part("ANIM", Data(count: 6)), frame, frame)
        XCTAssertEqual(PlaceWalk(file)?.isChanged, false)
        XCTAssertNil(PlaceWalk(P.webP(P.webPHead(0x02), P.part("ANMF", Data(count: 16) + P.part("XMP ", here)))))
        XCTAssertNil(PlaceWalk(P.webP(P.webPHead(0))), "no pixels")
    }

    // What it costs

    func testHostileFilesEnd() {
        let place = P.chunk("eXIf")
        let pixel = P.chunk("IDAT")
        var chunks = P.png()
        for _ in 0..<PlaceWalk.mostPieces * 2 { chunks += place + pixel }
        XCTAssertNil(PlaceWalk(chunks + P.chunk("IEND")), "more cuts than are made")
        var blocks = P.gif() + Data([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2])
        blocks += Data(repeating: 1, count: 2 * PlaceWalk.mostSteps + 2)
        XCTAssertNil(PlaceWalk(P.join(blocks, Data([0]), P.gifEnd)), "a GIF of blocks of one byte")
        XCTAssertNil(PlaceWalk(P.png(P.big(Int(UInt32.max), 4) + Data("IDAT".utf8))))
        XCTAssertNil(PlaceWalk(P.join(Data("RIFF".utf8), P.little(Int(UInt32.max), 4), Data("WEBP".utf8))))
    }

    func testMoreFramesThanAFilmHasAreTold() {
        let still = P.chunk("fcTL", Data(count: 26))
        let pixels = P.part("ANMF", Data(count: 16) + P.part("VP8L", Data([1])))
        for (what, frame, whole) in [
            ("GIF", P.gifFrame, { P.gif($0, P.gifEnd) }),
            ("PNG", still, { P.png(P.chunk("IDAT", Data([1])), $0, P.chunk("IEND")) }),
            ("WebP", pixels, { P.webP(P.webPHead(2), $0) }),
        ] as [(String, Data, (Data) -> Data)] {
            let most = P.join(Array(repeating: frame, count: PlaceWalk.mostFrames))
            var isTold = false
            XCTAssertNotNil(PlaceWalk(whole(most), &isTold), what)
            XCTAssertFalse(isTold, what)
            XCTAssertNil(PlaceWalk(whole(most + frame), &isTold), what)
            XCTAssertTrue(isTold, what)
        }
        var isTold = false
        XCTAssertNil(PlaceWalk(here, &isTold))
        XCTAssertFalse(isTold)
    }

    func testWritesInPiecesWhatItMakes() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let (from, to) = (folder.appendingPathComponent("a"), folder.appendingPathComponent("b"))
        let long = P.chunk("IDAT", Data(repeating: 7, count: 1 << 20 + 1))
        try P.png(P.chunk("eXIf", here), long, P.chunk("IEND")).write(to: from)
        try Data().write(to: to)
        let walk = try XCTUnwrap(PlaceWalk(Data(contentsOf: from, options: .mappedIfSafe), notes: turned))
        let handle = try FileHandle(forWritingTo: to)
        try walk.write(to: handle)
        try handle.close()
        XCTAssertEqual(try Data(contentsOf: to), walk.made())
        XCTAssertEqual("\(walk)", "PlaceWalk")
    }
}

extension XCTestCase {
    /// Cut off anywhere it is none, with a byte changed never the end of the app, as a part of other bytes the same.
    func checkBroken(_ file: Data, _ what: String, line: UInt = #line) {
        let notes = PictureNotes(turn: 6)
        for length in 0..<file.count {
            XCTAssertNil(PlaceWalk(file.prefix(length)), "\(what), \(length) bytes", line: line)
        }
        for at in file.indices {
            for value in [0, 0x7F, 0x80, 0xFF] as [UInt8] {
                var changed = file
                changed[at] = value
                guard let made = PlaceWalk(changed, notes: notes)?.made() else { continue }
                XCTAssertEqual(PlaceWalk(made)?.isChanged, false, "\(what), byte \(at)", line: line)
            }
        }
        let within = (Data(repeating: 1, count: 7) + file).dropFirst(7)
        XCTAssertEqual(PlaceWalk(within, notes: notes)?.made(), PlaceWalk(file, notes: notes)?.made(), what, line: line)
    }
}
