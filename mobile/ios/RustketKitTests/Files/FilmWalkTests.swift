import Foundation
import XCTest

@testable import RustketKit

private typealias P = PictureParts

/// The boxes of a film, made by hand: what the app's own export has written is read by the same rules.
final class FilmWalkTests: XCTestCase {
    private func box(_ name: String, _ parts: Data...) -> Data {
        let body = P.join(parts)
        return P.join(P.big(body.count + 8, 4), name.data(using: .isoLatin1) ?? Data(), body)
    }

    private func track(_ kind: String, _ entries: Data = Data(), more: Data = Data()) -> Data {
        let handler = box("hdlr", Data(count: 8), Data(kind.utf8), Data(count: 12))
        let table = box("stsd", P.big(0, 4), P.big(1, 4), entries)
        return box(
            "trak", box("tkhd", Data(count: 84)),
            box("mdia", handler, box("minf", box("stbl", table, box("stco", Data("loci".utf8))))), more)
    }

    private func notes(_ keys: String..., space: String = "mdta") -> Data {
        let all = keys.enumerated().map { number, key in
            P.join(P.big(16 + key.utf8.count + 4, 4), P.big(number + 1, 4), box("keyd", Data((space + key).utf8)))
        }
        return track("meta", box("mebx", Data(count: 8), box("keys", P.join(all))))
    }

    private func film(_ parts: Data..., before: Data = Data()) -> Data {
        P.join(
            box("ftyp", Data("qt  ".utf8)), before, box("mdat", Data("loci \u{A9}xyz GPS".utf8)),
            box("moov", box("mvhd", Data(count: 100)), P.join(parts)))
    }

    private func isClean(_ film: Data) throws -> Bool {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try film.write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        return try FilmWalk.hasNoPlace(file)
    }

    func testAFilmWithoutAPlacePasses() throws {
        let known = notes("com.apple.quicktime.video-orientation", "com.apple.quicktime.detected-face")
        let make = box("udta", box("\u{A9}mak", Data("Trial".utf8)))
        for file in [
            film(track("vide")), film(track("vide"), track("soun"), track("tmcd"), known, make),
            film(track("vide"), before: P.join(box("free", Data(count: 30)), box("wide"))),
            // The last box may leave its length open.
            P.join(film(track("vide")), P.big(0, 4), Data("mdat".utf8), P.here),
            P.join(film(track("vide")), P.big(1, 4), Data("mdat".utf8), P.big(20, 8), P.here),
        ] {
            XCTAssertTrue(try isClean(file))
        }
    }

    func testAPlaceIsFoundWhereverItStands() throws {
        let place = Data("+38.7200-009.1400/".utf8)
        let word = Data("mdtacom.apple.quicktime.location.ISO6709".utf8)
        let video = track("vide")
        let parts: [(String, Data)] = [
            ("the old word", box("udta", box("\u{A9}xyz", place))),
            ("the word of phones", box("udta", box("loci", place))),
            ("Apple's word", box("meta", box("keys", word), box("ilst", place))),
            ("in the user data", box("udta", box("meta", box("keys", word)))),
            ("in a track", track("vide", more: box("udta", box("\u{A9}xyz", place)))),
            ("in the notes of a track", track("vide", more: box("meta", box("keys", word)))),
            ("XMP", box("udta", box("XMP_", Data("<x/>".utf8)))), ("a dash camera", box("gps ", place)),
            ("the old word alone", box("\u{A9}xyz", place)),
            ("a track of places", notes("com.apple.quicktime.location.ISO6709")),
            ("among others", notes("com.apple.quicktime.detected-face", "com.apple.quicktime.location.ISO6709")),
            ("a track of a name not known", notes("com.example.where")),
            ("a track of a space not known", notes("com.apple.quicktime.detected-face", space: "mdtb")),
            ("a track of an action camera", track("meta", box("gpmd", Data(count: 8)))),
            ("a track of a kind not known", track("camm")), ("a track of nothing", track("meta")),
        ]
        for (what, part) in parts {
            XCTAssertFalse(try isClean(film(video, part)), what)
            XCTAssertFalse(try isClean(film(part, video)), what)
        }
    }

    func testWhatIsNotUnderstoodDoesNotPass() throws {
        let whole = film(track("vide"))
        var deep = track("vide")
        for _ in 0...FilmWalk.mostDepth { deep = box("trak", deep) }
        let files: [(String, Data)] = [
            ("nothing", Data()), ("no head", box("mdat")), ("words behind", whole + P.here),
            ("a box not known", whole + box("uuid", P.here)), ("words in what is free", whole + box("free", P.here)),
            ("a box that is too long", whole + P.big(9, 4) + Data("mdat".utf8)),
            ("a box that is too short", whole + P.big(7, 4) + Data("mdat".utf8)),
            ("a length of all bits", whole + P.big(1, 4) + Data("mdat".utf8) + Data(repeating: 0xFF, count: 8)),
            ("too deep", film(deep)), ("a track without media", film(box("trak", box("mdia")))),
            ("too many boxes", film(P.join(Array(repeating: box("free"), count: FilmWalk.mostBoxes)))),
        ]
        for (what, file) in files { XCTAssertFalse(try isClean(file), what) }
        for length in 0..<whole.count where length != whole.count {
            XCTAssertFalse(try isClean(whole.prefix(length)), "\(length) bytes")
        }
    }
}
