import Foundation
import XCTest

@testable import RustketKit

private typealias P = PictureParts

final class PlaceWalkJPEGTests: XCTestCase {
    private let here = PictureParts.here

    private func walked(_ file: Data, _ notes: PictureNotes = PictureNotes(), line: UInt = #line) throws -> Data {
        let made = try XCTUnwrap(PlaceWalk(file, notes: notes), line: line).made()
        XCTAssertEqual(PlaceWalk(made)?.isChanged, false, "what is made is clean", line: line)
        return made
    }

    func testEveryPartThatIsNotKnownGoes() throws {
        let clean = P.jpeg(P.jfif)
        let extended = Data("http://ns.adobe.com/xmp/extension/\0".utf8) + Data(repeating: 65, count: 40) + here
        var parts: [(String, Data)] = [
            ("Exif", P.exif(P.placedExif(turn: 6))), ("Exif that is none", P.exif(here)), ("XMP", P.xmp("HERE")),
            ("extended XMP", P.segment(0xE1, extended) + P.segment(0xE1, extended)),
            ("IPTC", P.segment(0xED, Data("Photoshop 3.0\08BIM\u{4}\u{4}HERE".utf8))),
            ("comment", P.segment(0xFE, here)),
            ("other pictures", P.segment(0xE2, Data("MPF\0HERE".utf8))),
            ("small picture", P.segment(0xE0, Data("JFXX\0\u{10}".utf8) + P.jpeg(P.exif(here)))),
            ("a second JFIF", P.jfif), ("bytes between", here), ("bytes that fill up", Data([0xFF, 0xFF, 0xFF])),
            ("a colour mark that is none", P.segment(0xEE, Data("Adobe".utf8) + here)),
            ("colours of another name", P.segment(0xE2, Data("ICC_PROFILES".utf8) + here)),
        ]
        for mark in 0xE0...0xEF as ClosedRange<UInt8> { parts.append(("part \(mark)", P.segment(mark, here))) }
        for (what, part) in parts {
            for file in [
                P.join(P.start, P.jfif, part, P.body, P.end), P.join(P.start, P.jfif, P.body, part, P.end),
                P.join(P.start, P.jfif, P.table, part, part, P.codes, P.frame(), P.pixels, P.end),
            ] {
                // Behind pixels these bytes are pixels.
                if what == "bytes between", file.range(of: P.pixels + part) != nil { continue }
                XCTAssertEqual(PlaceWalk(file)?.isChanged, true, what)
                XCTAssertEqual(try walked(file), clean, what)
            }
        }
    }

    func testWhatStandsBehindTheEndGoes() throws {
        for tail in [here, P.jpeg(P.exif(P.placedExif())), P.join(Data(count: 9), P.end)] {
            XCTAssertEqual(try walked(P.jpeg(P.jfif) + tail), P.jpeg(P.jfif))
        }
    }

    func testTheNotesStandBehindTheJFIF() throws {
        for turn in 1...8 {
            for date in [nil, "2026:12:30 12:00:00"] {
                let notes = PictureNotes(turn: turn, date: date)
                let own = notes.exif.map(P.exif) ?? Data()
                XCTAssertEqual(try walked(P.jpeg(P.jfif, P.exif(here)), notes), P.jpeg(P.jfif, own))
                XCTAssertEqual(try walked(P.jpeg(P.exif(here), P.jfif), notes), P.jpeg(P.jfif, own))
                XCTAssertEqual(try walked(P.jpeg(P.exif(here)), notes), P.jpeg(own))
                // Its own is not written a second time.
                XCTAssertEqual(try walked(P.jpeg(own, P.xmp("HERE")), notes), P.jpeg(own))
            }
        }
    }

    func testTheSmallPictureOfTheJFIFGoes() throws {
        let body = Data("JFIF\0".utf8) + Data([1, 1, 0, 0, 1, 0, 1, 1, 1]) + Data("HER".utf8)
        XCTAssertEqual(try walked(P.jpeg(P.segment(0xE0, body))), P.jpeg(P.jfif))
    }

    func testColoursStay() throws {
        let adobe = P.segment(0xEE, Data("Adobe".utf8) + Data([0, 100, 0, 0, 0, 0, 2]))
        func profile(_ number: UInt8) -> Data {
            P.segment(0xE2, Data("ICC_PROFILE\0".utf8) + Data([number, 3]) + Data(repeating: number, count: 300))
        }
        let file = P.jpeg(P.jfif, profile(1), profile(2), profile(3), adobe)
        XCTAssertEqual(PlaceWalk(file)?.isChanged, false)
        let longer = P.segment(0xEE, Data("Adobe".utf8) + Data([0, 100, 0, 0, 0, 0, 2]) + here)
        XCTAssertEqual(try walked(P.jpeg(longer)), P.jpeg(adobe))
    }

    func testEveryKindOfPixelsStays() throws {
        // Stuffed bytes, all marks to start again, several scans with tables between them.
        let marks = P.join((0xD0...0xD7).map { Data([5, 0xFF, 0, 6, 0xFF, $0]) })
        let progressive = P.join(P.table, P.codes, P.frame(mark: 0xC2), P.scan, marks, P.codes, P.scan, marks, P.scan)
        // The height comes behind the first scan.
        let late = P.join(P.table, P.codes, P.frame(height: 0), P.scan, marks, P.segment(0xDC, P.big(8, 2)))
        for body in [progressive, late] {
            let clean = P.join(P.start, body, P.end)
            XCTAssertEqual(PlaceWalk(clean)?.isChanged, false)
            XCTAssertEqual(try walked(P.join(P.start, P.exif(here), body, P.end, here)), clean)
            checkBroken(P.join(P.start, P.exif(here), body, P.end), "JPEG")
        }
        checkBroken(P.jpeg(P.jfif, P.exif(here)), "small JPEG")
    }

    func testAFileThatIsNotUnderstoodIsNone() {
        let scan = P.scan
        let files: [(String, Data)] = [
            ("no pixels", P.join(P.start, P.table, P.codes, P.frame(), P.end)),
            ("pixels without a frame", P.join(P.start, P.table, P.codes, scan, P.end)),
            ("two frames", P.jpeg(P.frame())), ("no height", P.join(P.start, P.frame(height: 0), scan, P.end)),
            ("a height too early", P.jpeg(P.segment(0xDC, P.big(8, 2)))), ("two starts", P.jpeg(P.start)),
            ("without a loss", P.join(P.start, P.frame(mark: 0xC3), scan, P.end)),
            ("arithmetic", P.join(P.start, P.frame(mark: 0xC9), scan, P.end)),
            ("a mark of no kind", P.jpeg(P.segment(0xF0, here))), ("a bare mark", P.jpeg(Data([0xFF, 0x01]))),
            ("a length of one", P.jpeg(Data([0xFF, 0xE1, 0, 1]))),
            ("a length past the end", P.jpeg(Data([0xFF, 0xE1, 0xFF, 0xFF]))),
            ("words in a table", P.jpeg(P.segment(0xDB, Data([0]) + Data(count: 64) + here))),
            ("words in the codes", P.jpeg(P.segment(0xC4, Data([0]) + Data(count: 16) + here))),
            ("words in the interval", P.jpeg(P.segment(0xDD, here))),
            (
                "words in the frame",
                P.join(P.start, P.segment(0xC0, Data([8, 0, 8, 0, 8, 1, 1, 0x11, 0]) + here), scan, P.end)
            ),
            (
                "words in the scan",
                P.join(P.start, P.frame(), P.segment(0xDA, Data([1, 1, 0, 0, 63, 0]) + here), P.end)
            ),
        ]
        for (what, file) in files { XCTAssertNil(PlaceWalk(file), what) }
    }

    func testManyEmptyPartsEnd() throws {
        let comment = P.segment(0xFE)
        let many = P.join(Array(repeating: P.join(Array(repeating: comment, count: 1000)), count: 1000))
        XCTAssertEqual(try walked(P.jpeg(many)), P.jpeg())
        // Each a cut of its own.
        let cuts = P.join(Array(repeating: P.join(comment, P.segment(0xDB)), count: PlaceWalk.mostPieces + 1))
        XCTAssertNil(PlaceWalk(P.jpeg(cuts)))
        XCTAssertNil(PlaceWalk(P.start + Data(repeating: 0xFF, count: 1 << 20)))
    }
}
