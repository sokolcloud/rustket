import CoreGraphics
import ImageIO
import RustketCore
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the system hands over, on its way into the sheet. No failure names a file.
@MainActor
final class ChosenFilesTests: SendFilesStageCase {
    private var states: [String] {
        sheet.files.map {
            switch $0.state {
            case .preparing: "preparing"
            case .ready: "ready"
            case .failed: "failed"
            }
        }
    }

    private func ended(_ states: String...) async throws {
        try await waitUntil("each file has its end") { self.states == states }
    }

    /// The system's file is gone as soon as its handler has returned.
    func testAPhotoIsTakenInTheHandler() async throws {
        try await open()
        ChosenFiles.take([try photo("a.jpg"), try photo("b.jpg")], from: .photos, into: sheet)
        try await ended("ready", "ready")
        XCTAssertEqual(sheet.files.compactMap(\.name), ["a.jpg", "b.jpg"], "their order")
    }

    /// The clipboard's file has a random word for its name.
    func testAPictureOfTheClipboardIsCalledByItsKind() async throws {
        try await open()
        let bytes = try XCTUnwrap(Self.picture(40, 30, .systemTeal).pngData())
        let file = try source("0f-629eee904244.png", bytes)
        let nameless = provider(UTType.png.identifier) { $0(file, false, nil) }
        ChosenFiles.take([nameless, try photo("garden.jpg")], from: .clipboard, into: sheet)
        try await ended("ready", "ready")
        // How the cleaner ends a picture's name is its own.
        let names = sheet.files.map { ($0.name.map { $0 as NSString })?.deletingPathExtension }
        XCTAssertEqual(names, ["image", "garden"])
    }

    func testAPhotoThatDoesNotComeKeepsItsName() async throws {
        try await open()
        let none = provider(UTType.jpeg.identifier) { $0(nil, false, CocoaError(.fileReadUnknown)) }
        none.suggestedName = "IMG_0001"
        ChosenFiles.take([none], from: .photos, into: sheet)
        try await ended("failed")
        XCTAssertEqual(sheet.files.first?.name, "IMG_0001")
        try await sheetIsThere()
        let row = try XCTUnwrap(part("send.file.1"))
        XCTAssertTrue(row.label.contains("IMG_0001"), "it is not said")
    }

    func testWhatIsNeitherPictureNorFilmFails() async throws {
        try await open()
        let other = provider(UTType.vCard.identifier) { $0(nil, false, nil) }
        let none = provider(UTType.jpeg.identifier) { $0(nil, false, CocoaError(.fileReadUnknown)) }
        ChosenFiles.take([NSItemProvider(), other, none], from: .photos, into: sheet)
        try await ended("failed", "failed", "failed")
    }

    func testWhatIsTakenOfAProvider() {
        let cases: [(types: [String], taken: UTType?)] = [
            (["com.apple.live-photo-bundle", "public.jpeg", "com.apple.quicktime-movie"], .jpeg),
            (["com.apple.quicktime-movie", "public.heic"], .heic), (["com.apple.quicktime-movie"], .quickTimeMovie),
            (["public.mpeg-4"], .mpeg4Movie), (["com.apple.uikit.image", "public.png"], .png),
            (["com.apple.live-photo-bundle"], nil), (["public.vcard"], nil), ([], nil),
        ]
        for (number, one) in cases.enumerated() {
            XCTAssertEqual(ChosenFiles.type(of: one.types), one.taken, "case \(number)")
        }
    }

    /// Removed from the sheet, a film that the system still converts is stopped.
    func testTheWorkOfTheSystemIsStopped() async throws {
        try await open()
        let progress = Progress(totalUnitCount: 100)
        let provider = NSItemProvider()
        provider.registerFileRepresentation(
            forTypeIdentifier: UTType.mpeg4Movie.identifier, fileOptions: [], visibility: .all
        ) { _ in progress }
        ChosenFiles.take([provider], from: .photos, into: sheet)
        sheet.remove(sheet.files[0].id)
        try await waitUntil("it is stopped") { progress.isCancelled }
    }

    func testFilesAndAFolder() async throws {
        try await open()
        let folder = files.appendingPathComponent("folder", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let text = try source("a.txt", Data("words".utf8))
        ChosenFiles.take([text, folder, files.appendingPathComponent("gone.txt")], into: sheet)
        try await ended("ready", "failed", "failed")
        XCTAssertEqual(sheet.files.first?.symbol, .other)
    }

    /// The system's page leaves a copy of each in the app's folder for passing files.
    func testNoCopyOfTheSystemStays() async throws {
        try await open()
        let copies = try (0...AttachRules.most).map { try source("\($0).txt", Data("words".utf8)) }
        ChosenFiles.take(copies, into: sheet)
        try await waitUntil("each is gone, also the one without a place") {
            !copies.contains { FileManager.default.fileExists(atPath: $0.path) }
        }
        try await waitUntil("all are ready") { !self.states.contains("preparing") }
        XCTAssertFalse(states.contains("failed"))
        let caches = try FileManager.default.url(
            for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        let other = caches.appendingPathComponent("chosen \(UUID().uuidString).txt")
        try Data("words".utf8).write(to: other)
        defer { try? FileManager.default.removeItem(at: other) }
        let count = sheet.files.count
        sheet.remove(sheet.files[0].id)
        ChosenFiles.take([other], into: sheet)
        try await waitUntil("it is ready") { self.sheet.files.count == count && !self.states.contains("preparing") }
        try await settle()
        XCTAssertTrue(FileManager.default.fileExists(atPath: other.path), "what lies elsewhere is not ours")
    }

    /// The app was ended before it had taken them.
    func testCopiesOfAnEarlierProcessGo() throws {
        let (tmp, app) = (FileManager.default.temporaryDirectory, "test.\(UUID().uuidString)")
        let folder = tmp.appendingPathComponent("\(app)-Inbox", isDirectory: true)
        let other = tmp.appendingPathComponent("\(app)-Other", isDirectory: true)
        defer { for one in [folder, other] { try? FileManager.default.removeItem(at: one) } }
        for one in [folder, other] {
            try FileManager.default.createDirectory(at: one, withIntermediateDirectories: true)
            try Data("words".utf8).write(to: one.appendingPathComponent("a.txt"))
        }
        ChosenFiles.sweep(of: app)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder.path), [])
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: other.path), ["a.txt"])
        ChosenFiles.sweep(of: "\(app).none")
    }

    func testAPhotoKeepsItsTurnAndItsDate() throws {
        let image = UIImage(cgImage: try XCTUnwrap(Self.picture(40, 30).cgImage), scale: 1, orientation: .right)
        let day = "2026:12:30 10:20:30"
        let exif = kCGImagePropertyExifDictionary as String
        let bytes = try XCTUnwrap(
            ChosenFiles.jpeg(TakenPhoto(image: image, facts: [exif: ["DateTimeOriginal": day], "Orientation": 1])))
        let file = try XCTUnwrap(CGImageSourceCreateWithData(bytes as CFData, nil))
        let facts = try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(file, 0, nil) as? [String: Any])
        XCTAssertEqual(facts[kCGImagePropertyOrientation as String] as? Int, 6)
        XCTAssertEqual(facts[kCGImagePropertyPixelWidth as String] as? Int, 40)
        XCTAssertEqual((facts[exif] as? [String: Any])?["DateTimeOriginal"] as? String, day)
        XCTAssertEqual(
            ChosenFiles.name(of: Date(timeIntervalSince1970: 1_798_712_430), zone: .gmt), "IMG_20261231_102030.jpg")
    }

    // The place

    func testAStoppedPlaceIsTriedOnceMore() async throws {
        let made = CleanFile(
            url: files, type: "image/jpeg", fileExtension: "jpg", width: 1, height: 1)
        final class Count: @unchecked Sendable { var tries = 0, waits = 0 }
        for (errors, tries, end) in [
            ([PlaceError.interrupted], 2, nil), ([.interrupted, .interrupted], 2, FilePlaceError.unreadable),
            ([.unclean], 1, .unclean), ([.noRoom], 1, .noRoom), ([.noFolder], 1, .noRoom),
            ([.unreadable], 1, .unreadable), ([], 1, nil),
        ] as [([PlaceError], Int, FilePlaceError?)] {
            let count = Count()
            let cleaner = PlaceCleaner.made { _, _, _ in
                count.tries += 1
                if count.tries <= errors.count { throw errors[count.tries - 1] }
                return made
            } untilActive: {
                count.waits += 1
            }
            var thrown: (any Error)?
            do { _ = try await cleaner(files, files) { _ in } } catch { thrown = error }
            XCTAssertEqual(thrown as? FilePlaceError, end)
            XCTAssertEqual(thrown == nil, end == nil)
            XCTAssertEqual(count.tries, tries)
            XCTAssertEqual(count.waits, tries - 1)
        }
    }

    func testAPhotoGoesThroughTheAppsOwnCleaner() async throws {
        try await open(cleaner: PlaceCleaner.cleaner)
        ChosenFiles.take([try photo("a.jpg")], from: .photos, into: sheet)
        try await ended("ready")
        XCTAssertEqual(sheet.files.first?.sides?.width, 40)
    }
}
