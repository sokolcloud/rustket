import Foundation
import RustketCore
import XCTest

@testable import RustketKit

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
