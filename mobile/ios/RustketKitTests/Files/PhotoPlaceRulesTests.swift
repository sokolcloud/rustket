import Foundation
import XCTest

@testable import RustketKit

private typealias P = PictureParts

final class PhotoPlaceRulesTests: XCTestCase {
    func testAKindIsToldByItsBytes() {
        func file(_ brand: String) -> Data { P.join(P.big(16, 4), Data("ftyp\(brand)".utf8), P.big(0, 4)) }
        for brand in ["heic", "heix", "mif1", "msf1", "avif", "avis"] {
            XCTAssertEqual(MediaKind(head: file(brand)), .picture, brand)
        }
        for brand in ["isom", "mp42", "M4V ", "3gp4"] {
            XCTAssertEqual(MediaKind(head: file(brand)), .film(isQuickTime: false), brand)
        }
        XCTAssertEqual(MediaKind(head: file("qt  ")), .film(isQuickTime: true))
        XCTAssertEqual(MediaKind(head: P.join(P.big(8, 4), Data("wide".utf8))), .film(isQuickTime: true))
        for other in [Data(), Data([0xFF, 0xD8]), P.png(), Data("%PDF-1.7".utf8)] {
            XCTAssertEqual(MediaKind(head: other), .picture)
        }
    }

    func testAPlaceIsFoundInBytes() {
        let little = P.join(Data("II*\0".utf8), P.little(8, 4), P.little(1, 2), P.little(0x8825, 2), Data(count: 14))
        let found: [(String, Data)] = [
            ("Exif", P.placedExif()), ("Exif the other way round", little), ("XMP", Data(P.placedXMP().utf8)),
            ("an Exif that is cut", P.placedExif().prefix(20)), ("a city", Data("photoshop:City".utf8)),
            ("a country", Data("Iptc4xmpCore:CountryCode".utf8)), ("where", Data("Iptc4xmpExt:LocationShown".utf8)),
        ]
        for (what, data) in found {
            XCTAssertTrue(PlaceWords.stand(in: P.join(P.here, data, P.here)), what)
        }
        let own = PictureNotes(turn: 6, date: "2026:12:30 12:00:00").exif ?? Data()
        for data in [Data(), P.here, own, P.join(P.here, own, own)] { XCTAssertFalse(PlaceWords.stand(in: data)) }
    }

    func testADiskWithoutRoomIsTold() {
        func under(_ error: NSError) -> NSError {
            NSError(domain: "AVFoundationErrorDomain", code: -11800, userInfo: [NSUnderlyingErrorKey: error])
        }
        let full = [
            NSError(domain: NSPOSIXErrorDomain, code: Int(ENOSPC)),
            NSError(domain: NSPOSIXErrorDomain, code: Int(EDQUOT)),
            CocoaError(.fileWriteOutOfSpace) as NSError, NSError(domain: "AVFoundationErrorDomain", code: -11823),
            NSError(domain: NSOSStatusErrorDomain, code: -34),
        ]
        for error in full {
            XCTAssertEqual(PlaceError(error), .noRoom)
            XCTAssertEqual(PlaceError(under(under(error))), .noRoom)
        }
        XCTAssertEqual(PlaceError(under(NSError(domain: NSPOSIXErrorDomain, code: Int(EIO)))), .unclean)
        for error in PlaceError.allCases { XCTAssertEqual(PlaceError(error), error) }
    }

    func testAFileThatIsNotFinishedIsDeleted() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        func names() throws -> [String] { try FileManager.default.contentsOfDirectory(atPath: folder.path) }
        struct Stop: Error {}
        let none = try NewFile.put(into: folder, "jpg") { url in
            try P.here.write(to: url)
            XCTAssertTrue(url.lastPathComponent.hasSuffix(".new.jpg"))
            return nil
        }
        XCTAssertNil(none)
        XCTAssertEqual(try names(), [])
        XCTAssertThrowsError(
            try NewFile.put(into: folder, "jpg") { url in
                try P.here.write(to: url)
                throw Stop()
            })
        XCTAssertEqual(try names(), [])
        let made = try NewFile.put(into: folder, "jpg") { url in
            try P.here.write(to: url)
            return ("image/jpeg", 1, 2)
        }
        XCTAssertEqual(try names(), [made?.url.lastPathComponent])
        XCTAssertEqual(made.map { "\($0)" }, "CleanFile")
    }
}
