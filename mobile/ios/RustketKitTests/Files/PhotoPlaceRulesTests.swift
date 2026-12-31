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
            ("a part of the place", Data("exif:GPSAreaInformation".utf8)),
            ("another prefix", Data("e:GPSLongitude".utf8)),
        ]
        for (what, data) in found {
            XCTAssertTrue(PlaceWords.stand(in: P.join(P.here, data, P.here)), what)
        }
        let own = PictureNotes(turn: 6, date: "2026:12:30 12:00:00").exif ?? Data()
        for data in [Data(), P.here, own, P.join(P.here, own, own)] { XCTAssertFalse(PlaceWords.stand(in: data)) }
        // Four bytes that pixels have by chance. In the head of a film there are none.
        let short = ["loci", ":GPS", "GPSL", "MM\0*\0\u{1}\u{2}\u{3}", "II*\0\u{1}\u{2}\u{3}\u{4}"]
        for data in short.map({ Data($0.utf8) }) + [P.join(Data([0xA9]), Data("xyz".utf8))] {
            XCTAssertFalse(PlaceWords.stand(in: P.join(P.here, data, P.here)))
            XCTAssertTrue(PlaceWords.stand(inHead: P.join(P.here, data, P.here)))
        }
    }

    func testManyDirectoriesEnd() {
        // Each start leads through the same 4000 entries.
        func file(_ starts: Int) -> Data {
            let start = P.join(Data("MM\0*".utf8), P.big(8, 4), P.big(4000, 2))
            return P.join(P.join(Array(repeating: start, count: starts)), Data(count: 4001 * 12))
        }
        XCTAssertFalse(PlaceWords.stand(in: file(20)))
        XCTAssertTrue(PlaceWords.stand(in: file(26)), "more entries than are looked at")
    }

    func testWhatStoppedTheWorkIsTold() {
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
        for code in [-11847, -11819] {
            let error = NSError(domain: "AVFoundationErrorDomain", code: code)
            XCTAssertEqual(PlaceError(error), .interrupted)
            XCTAssertEqual(PlaceError(under(error)), .interrupted)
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
    /// A folder of its own for the test, deleted at the end.
    private func folder() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return folder
    }

    func testNoFileIsWrittenOver() async throws {
        let folder = try folder()
        for name in ["a.new.jpg", "b.jpg"] { try P.here.write(to: folder.appendingPathComponent(name)) }
        for name in ["a", "b"] {
            XCTAssertThrowsError(
                try NewFile.put(into: folder, "jpg", name: name) { url in
                    try Data([1]).write(to: url)
                    return ("image/jpeg", 1, 2)
                })
        }
        let left = try FileManager.default.contentsOfDirectory(atPath: folder.path)
        XCTAssertEqual(left.sorted(), ["a.new.jpg", "b.jpg"])
        for name in left { XCTAssertEqual(try Data(contentsOf: folder.appendingPathComponent(name)), P.here) }
    }

    /// The system's work on a film can go on for long after it was told to stop.
    func testACancelledCallDoesNotWaitForItsFile() async throws {
        let file = try folder().appendingPathComponent("a")
        let (begun, end) = (Answer<Void>(), Answer<Void>())
        let isTold = Answer<Bool>()
        let task = Task {
            try await NewFile.fill(file) { isStopped in
                begun.give(.success(()))
                try await end.value()
                try P.here.write(to: file)
                isTold.give(.success(isStopped()))
            }
        }
        try await begun.value()
        task.cancel()
        // Ends the work all the same when the call waits for it.
        let limit = Task {
            try await Task.sleep(for: .seconds(20))
            end.give(.success(()))
        }
        do {
            try await task.value
            XCTFail("it goes on")
        } catch {
            XCTAssertTrue(error is CancellationError)
        }
        limit.cancel()
        XCTAssertFalse(end.isGiven)
        end.give(.success(()))
        let wasTold = try await isTold.value()
        XCTAssertTrue(wasTold)
        for _ in 0..<1000 where FileManager.default.fileExists(atPath: file.path) {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path), "what was written late")
    }

    func testAFileThatIsFilledStays() async throws {
        let file = try folder().appendingPathComponent("a")
        try await NewFile.fill(file) { _ in try P.here.write(to: file) }
        XCTAssertEqual(try Data(contentsOf: file), P.here)
        struct Stop: Error {}
        do {
            try await NewFile.fill(file) { _ in throw Stop() }
            XCTFail("the work's own error")
        } catch {
            XCTAssertTrue(error is Stop)
        }
    }

    func testTheFirstAnswerCounts() async throws {
        let answer = Answer<Int>()
        XCTAssertNoThrow(try answer.check())
        XCTAssertTrue(answer.give(.success(1)))
        XCTAssertFalse(answer.give(.success(2)))
        XCTAssertThrowsError(try answer.check())
        let value = try await answer.value()
        XCTAssertEqual(value, 1)
    }
}
