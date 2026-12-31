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
        var all: [Data] = []
        for (number, key) in keys.enumerated() {
            let (size, name) = (key.utf8.count + 20, Data((space + key).utf8))
            all.append(P.join(P.big(size, 4), P.big(number + 1, 4), box("keyd", name)))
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
        let date = box("udta", box("date", Data(taken.utf8)))
        let all = words([
            ("com.apple.quicktime.creationdate", taken), ("com.apple.quicktime.make", "Trial"),
            ("com.apple.quicktime.model", "One"),
        ])
        for file in [
            film(track("vide")), film(track("vide"), track("soun"), track("tmcd"), known, all),
            film(track("vide"), date), film(track("vide"), words([])),
            film(track("vide"), before: P.join(box("free", Data(count: 30)), box("wide"))),
            // The last box may leave its length open.
            P.join(film(track("vide")), P.big(0, 4), Data("mdat".utf8), P.here),
            P.join(film(track("vide")), P.big(1, 4), Data("mdat".utf8), P.big(20, 8), P.here),
        ] {
            XCTAssertTrue(try isClean(file))
        }
    }

    private let taken = "2026-12-31T06:15:00Z"

    /// As the system writes words into a QuickTime film: the keys, then the texts by their numbers.
    private func words(_ all: [(key: String, text: String)], more: Data = Data(), number: Int = 1) -> Data {
        let texts = all.enumerated().map { at, word in
            let text = box("data", P.big(1, 4), P.big(0x55C4, 4), Data(word.text.utf8))
            return P.join(P.big(text.count + 8, 4), P.big(at + number, 4), text)
        }
        let keys = P.join(all.map { box("mdta", Data($0.key.utf8)) })
        return box("meta", box("keys", P.big(0, 4), P.big(all.count, 4), keys), box("ilst", P.join(texts)), more)
    }

    func testAFilmTellsItsDateWithoutAZoneAndNothingElse() throws {
        let date = "com.apple.quicktime.creationdate"
        let video = track("vide")
        var parts: [(String, Data)] = [
            ("a number of no key", words([(date, taken)], number: 2)),
            ("a number of none", words([(date, taken)], number: 0)),
            ("one good, one not", words([(date, taken), ("com.apple.quicktime.software", "1")])),
            ("no texts", box("meta", box("keys", Data(count: 8)))), ("no keys", box("meta", box("ilst"))),
            ("a word of a track", track("vide", more: words([(date, taken)]))),
            ("a word of a track, the other way", track("vide", more: box("udta", box("date", Data(taken.utf8))))),
            ("a word beside the date", box("udta", box("date", Data(taken.utf8)), box("\u{A9}swr", Data("1".utf8)))),
            ("no date", box("udta", box("\u{A9}mak", Data("Trial".utf8)))),
        ]
        for name in ["software", "camera.lens_model", "copyright", "content.identifier", "title", "comment"] {
            parts.append((name, words([("com.apple.quicktime.\(name)", "1")])))
        }
        for text in ["2026-12-31T12:00:00+0545", "2026-12-31T12:00:00+05:45", "2026-12-31", taken + "+0545", ""] {
            parts.append(("the date \(text)", words([(date, text)])))
            parts.append(("the old date \(text)", box("udta", box("date", Data(text.utf8)))))
        }
        for (what, part) in parts { XCTAssertFalse(try isClean(film(video, part)), what) }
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
            ("a track of a kind not known", track("camm")),
            // Drones and dash cameras write the place for each second.
            ("a track of texts", track("text")), ("subtitles", track("sbtl")), ("other subtitles", track("subt")),
            ("captions", track("clcp")), ("a track of nothing", track("meta")),
        ]
        for (what, part) in parts {
            XCTAssertFalse(try isClean(film(video, part)), what)
            XCTAssertFalse(try isClean(film(part, video)), what)
        }
    }

    func testAHeadThatIsTooLongIsNotRead() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: url) }
        let start = P.join(film(track("vide")), P.big(FilmWalk.mostHead + 1 + 8, 4), Data("free".utf8))
        try start.write(to: url)
        // The rest is a hole in the file: zeros that take no room.
        let file = try FileHandle(forWritingTo: url)
        try file.truncate(atOffset: UInt64(start.count + FilmWalk.mostHead + 1))
        try file.close()
        XCTAssertFalse(try FilmWalk.hasNoPlace(url))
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
        // Lengths that no file has, in 64 bits.
        for length in [1 << 56 + 16, Int.max, Int.min, -1, 15] {
            let long = P.join(whole, P.big(1, 4), Data("mdat".utf8), P.big(length, 8))
            XCTAssertFalse(try isClean(long), "a length of \(length)")
        }
        for length in 0..<whole.count where length != whole.count {
            XCTAssertFalse(try isClean(whole.prefix(length)), "\(length) bytes")
        }
    }
}
