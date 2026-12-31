import Foundation
import RustketCore
import XCTest

@testable import RustketKit

#if canImport(AVFoundation)
    import AVFoundation
#endif

@MainActor
final class SharedCopiesTests: XCTestCase {
    private var dirs: TempDirs!
    private var source: URL!
    private var folder: URL!

    override func setUp() async throws {
        dirs = try TempDirs()
        source = dirs.root.appendingPathComponent("core.bin")
        folder = dirs.root.appendingPathComponent("shared", isDirectory: true)
        try Data("words".utf8).write(to: source)
    }

    override func tearDown() async throws { dirs.remove() }

    private func file(_ path: String? = nil) -> LocalFile {
        LocalFile(path: path ?? source.path, type: nil, bytes: 5)
    }

    private var left: [String] { (try? FileManager.default.subpathsOfDirectory(atPath: folder.path)) ?? [] }

    #if canImport(AVFoundation)
        /// Of this Mac or of the network.
        func testAFilmLoadsNothingThatItNamesElsewhere() async throws {
            for type in [nil, "video/mp4"] {
                let film = LocalFile(path: source.path, type: type, bytes: 5).film
                XCTAssertEqual(film.referenceRestrictions, .forbidAll)
            }
        }
    #endif

    func testEachCopyHasAFolderOfItsOwnAndGoesWithIt() async throws {
        let disk = SharedFolder(folder)
        let copies = SharedCopies(disk)
        let one = try await copies.make(file(), as: "Отчёт 😀.pdf")
        let other = try await copies.make(file(), as: "Отчёт 😀.pdf")
        XCTAssertNotEqual(one, other)
        XCTAssertEqual(one.lastPathComponent, "Отчёт 😀.pdf")
        XCTAssertEqual(try Data(contentsOf: one), Data("words".utf8))
        copies.remove(one)
        try await waitUntil("removed") { left.count == 2 }
        XCTAssertTrue(disk.isThere(other.path))
        copies.drop()
        try await waitUntil("removed") { left.isEmpty }
        XCTAssertEqual(try Data(contentsOf: source), Data("words".utf8), "the core's file stays")
    }

    /// Many marks on one letter: shorter than the limit, and refused by the disk of an iPhone.
    func testANameOfManyMarksIsCopiedAllTheSame() async throws {
        let copies = SharedCopies(SharedFolder(folder))
        for count in [40, 70, 90] {
            let name = CopyName.of("e" + String(repeating: "\u{301}", count: count) + ".pdf", type: nil)
            let copy = try await copies.make(file(), as: name)
            XCTAssertEqual(copy.pathExtension, "pdf", "\(count)")
            XCTAssertEqual(try Data(contentsOf: copy), Data("words".utf8), "\(count)")
        }
        XCTAssertEqual(left.filter { $0.contains("/") }.count, 3, "no folder of a refused one stays")
        XCTAssertEqual(left.count, 6)
    }

    func testAFullDiskIsNotTriedTwiceAndIsNamed() async throws {
        let disk = FakeDisk()
        disk.refuseCopies(.Storage(failure: .full))
        do {
            _ = try await SharedCopies(disk).make(file(), as: "a.pdf")
            XCTFail("copied")
        } catch { XCTAssertEqual(error as? FfiError, .Storage(failure: .full)) }
        XCTAssertEqual(SharedFolder.failure(CocoaError(.fileWriteOutOfSpace)), .Storage(failure: .full))
        XCTAssertEqual(SharedFolder.failure(CocoaError(.fileWriteNoPermission)), .Storage(failure: .other))
    }

    func testACopyThatFailsLeavesNoFolder() async throws {
        let disk = SharedFolder(folder)
        do {
            _ = try await disk.copy(source.path, as: String(repeating: "a", count: 300))
            XCTFail("copied")
        } catch { XCTAssertEqual(error as? FfiError, .Storage(failure: .other)) }
        XCTAssertEqual(left, [])
    }

    func testAWholeFileAndAPDF() async throws {
        let disk = SharedFolder(folder)
        let whole = await disk.whole(source.path)
        XCTAssertEqual(whole, Data("words".utf8))
        let none = await disk.whole(dirs.root.path)
        XCTAssertNil(none)
        let isThere = await disk.isReadablePDF(folder.path)
        XCTAssertFalse(isThere)
        #if canImport(CoreGraphics)
            let pdf = dirs.root.appendingPathComponent("core.any")
            let page = NSMutableData()
            let consumer = try XCTUnwrap(CGDataConsumer(data: page))
            let context = try XCTUnwrap(CGContext(consumer: consumer, mediaBox: nil, nil))
            context.beginPDFPage(nil)
            context.endPDFPage()
            context.closePDF()
            try (page as Data).write(to: pdf)
            let isReadable = await disk.isReadablePDF(pdf.path)
            XCTAssertTrue(isReadable)
            try Data("%PDF-1.7 words".utf8).write(to: pdf)
            let isBroken = await disk.isReadablePDF(pdf.path)
            XCTAssertFalse(isBroken)
        #endif
    }

    func testACopyThatIsReadyAfterTheSessionGoes() async throws {
        let disk = FakeDisk()
        let copies = SharedCopies(disk)
        let gate = disk.holdCopies()
        let making = Task { try await copies.make(file(), as: "a") }
        try await Task.sleep(nanoseconds: 1_000_000)
        await Task.yield()
        copies.drop()
        gate.open()
        let made = await making.result
        XCTAssertThrowsError(try made.get())
        XCTAssertEqual(disk.copies, [])
    }

    func testTheStartTakesAllAndNothingElseCanBeRemoved() async throws {
        let disk = SharedFolder(folder)
        try await disk.sweep()
        _ = try await disk.copy(source.path, as: "a")
        await disk.remove(source)
        XCTAssertTrue(disk.isThere(source.path))
        try await disk.sweep()
        XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path))
        XCTAssertTrue(disk.isThere(source.path))
    }

    /// Its error names no path, and a link is no file.
    func testWhatIsNotThereIsNotCopied() async throws {
        let disk = SharedFolder(folder)
        let link = dirs.root.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: source)
        for (index, path) in [link.path, dirs.root.path, dirs.root.path + "/none"].enumerated() {
            XCTAssertFalse(disk.isThere(path), "\(index)")
            let start = await disk.start(of: path, 5)
            XCTAssertNil(start, "\(index)")
            do {
                _ = try await disk.copy(path, as: "a")
                XCTFail("\(index)")
            } catch {
                XCTAssertEqual(error as? FfiError, .Storage(failure: .other), "\(index)")
            }
        }
        XCTAssertEqual(left, [])
        let start = await disk.start(of: source.path, 3)
        XCTAssertEqual(start, Data("wor".utf8))
    }
}
