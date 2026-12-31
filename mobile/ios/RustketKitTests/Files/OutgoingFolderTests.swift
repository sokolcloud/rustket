import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The folders of the files that are to be sent, on a real disk. No failure prints a path.
final class OutgoingFolderTests: XCTestCase {
    private var dirs: TempDirs!
    private var root: URL { dirs.root.appendingPathComponent("outgoing", isDirectory: true) }
    private var disk: OutgoingFolder!

    override func setUpWithError() throws {
        dirs = try TempDirs()
        disk = OutgoingFolder(root)
    }

    override func tearDown() { dirs.remove() }

    private func source(_ name: String = "plan.pdf", _ data: Data = Data("words".utf8)) throws -> URL {
        let file = dirs.root.appendingPathComponent(name)
        try data.write(to: file)
        return file
    }

    private func take(
        _ file: URL, name: String? = nil, type: String? = nil, limit: UInt64 = 1000, by disk: OutgoingFolder? = nil
    ) throws -> StagedFile {
        try (disk ?? self.disk).take(.file(file), name: name, type: type, limit: limit)
    }

    private var left: [String] { (try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? [] }

    private func fails(_ problem: FileProblem, line: UInt = #line, _ call: () throws -> StagedFile) {
        XCTAssertThrowsError(try call(), line: line) { XCTAssertEqual($0 as? FileProblem, problem, line: line) }
        XCTAssertEqual(left.count, 0, "nothing half made stays", line: line)
    }

    func testAFileIsOursAtOnce() throws {
        let given = try source("plan\u{202E}.pdf")
        let file = try take(given, type: "Application/PDF; x=1")
        try FileManager.default.removeItem(at: given)
        XCTAssertEqual(file.name, "plan.pdf")
        XCTAssertEqual(file.type, "application/pdf")
        XCTAssertEqual(file.size, 5)
        XCTAssertNil(file.sides)
        XCTAssertEqual(try Data(contentsOf: file.url), Data("words".utf8))
        XCTAssertEqual(file.url.lastPathComponent, file.name)
        XCTAssertEqual(left, [file.folder.lastPathComponent])
    }

    func testTheBytesOfTheClipboard() throws {
        let file = try disk.take(.data(Data([1, 2])), name: nil, type: "image/png", limit: 10)
        XCTAssertEqual(file.name, "image.png")
        XCTAssertEqual(file.size, 2)
        XCTAssertEqual(try Data(contentsOf: file.url), Data([1, 2]))
        fails2(.empty) { try self.disk.take(.data(Data()), name: nil, type: "image/png", limit: 10) }
        fails2(.tooLarge(max: 1)) { try self.disk.take(.data(Data([1, 2])), name: nil, type: nil, limit: 1) }
    }

    private func fails2(_ problem: FileProblem, line: UInt = #line, _ call: () throws -> StagedFile) {
        XCTAssertThrowsError(try call(), line: line) { XCTAssertEqual($0 as? FileProblem, problem, line: line) }
        XCTAssertEqual(left.count, 1, line: line)
    }

    func testTwoFilesOfOneNameDoNotMeet() throws {
        let given = try source()
        let files = [try take(given), try take(given)]
        XCTAssertNotEqual(files[0].folder, files[1].folder)
        XCTAssertEqual(files.map(\.name), ["plan.pdf", "plan.pdf"])
    }

    func testWhatIsNoFileIsNotTaken() throws {
        let given = try source()
        let link = dirs.root.appendingPathComponent("link.pdf")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: given)
        fails(.unreadable) { try take(link) }
        fails(.unreadable) { try take(dirs.root) }
        fails(.unreadable) { try take(dirs.root.appendingPathComponent("none")) }
        fails(.unreadable) { try take(URL(string: "https://chat.example/a.pdf")!) }
        fails(.empty) { try take(try source("empty", Data())) }
        fails(.tooLarge(max: 4)) { try take(given, limit: 4) }
        XCTAssertNoThrow(try take(given, limit: 5))
    }

    func testRoomIsKeptFreeOnTheDisk() throws {
        let given = try source()
        let reserve = OutgoingFolder.reserve
        fails(.noRoom) { try take(given, by: OutgoingFolder(root) { _ in reserve + 4 }) }
        fails(.noRoom) { try take(given, by: OutgoingFolder(root) { _ in 5 }) }
        XCTAssertNoThrow(try take(given, by: OutgoingFolder(root) { _ in reserve + 5 }))
        XCTAssertNoThrow(try take(given, by: OutgoingFolder(root) { _ in nil }))
        XCTAssertNotNil(OutgoingFolder.free(at: dirs.root))
    }

    /// One letter with so many marks that no disk of Apple's takes it.
    func testANameThatTheDiskRefuses() throws {
        let name = "a" + String(repeating: "\u{0301}", count: 90) + ".pdf"
        let file = try take(try source(), name: name, type: "application/pdf")
        XCTAssertTrue([name, "file.pdf"].contains(file.name))
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.url.path))
    }

    /// It goes between the look at it and the copy.
    func testNothingHalfMadeStays() throws {
        let given = try source()
        fails(.unreadable) {
            try take(
                given,
                by: OutgoingFolder(root) { _ in
                    try? FileManager.default.removeItem(at: given)
                    return nil
                })
        }
    }

    #if canImport(Darwin)
        func testTheFolderIsInNoBackup() throws {
            _ = try take(try source())
            var root = root
            root.removeAllCachedResourceValues()
            XCTAssertEqual(try root.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
        }
    #endif

    // Cleaning

    private func cleaner(
        _ data: Data = Data("clean".utf8), ending: String = "jpg", to other: URL? = nil
    ) -> FileCleaner {
        { _, folder, progress in
            progress(0.5)
            let made = (other ?? folder).appendingPathComponent("\(UUID().uuidString).\(ending)")
            try data.write(to: made)
            return CleanedFile(url: made, type: "image/jpeg", ending: ending, width: 40, height: 30)
        }
    }

    private func clean(_ file: StagedFile, _ cleaner: FileCleaner?, limit: UInt64 = 1000) async throws -> StagedFile {
        try await disk.clean(file, by: cleaner, limit: limit) { _ in }
    }

    private func names(_ file: StagedFile) throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: file.folder.path)
    }

    func testACleanFileTakesThePlaceOfTheOther() async throws {
        let raw = try take(try source("IMG_1.HEIC", Data("place".utf8)), type: "image/heic")
        let file = try await clean(raw, cleaner())
        XCTAssertEqual(file.name, "IMG_1.jpg")
        XCTAssertEqual(file.type, "image/jpeg")
        XCTAssertEqual(file.sides?.width, 40)
        XCTAssertEqual(file.sides?.height, 30)
        XCTAssertEqual(try names(file), ["IMG_1.jpg"], "the one with the place is gone")
        XCTAssertEqual(try Data(contentsOf: file.url), Data("clean".utf8))
        // Of the same name as before.
        let again = try await clean(file, cleaner(Data("more".utf8)))
        XCTAssertEqual(try names(again), ["IMG_1.jpg"])
        XCTAssertEqual(again.size, 4)
    }

    /// The copy was a clone, the clean one is not.
    func testRoomIsKeptFreeForTheCleanFile() async throws {
        let given = try source()
        let raw = try take(given)
        for (left, isTaken) in [(OutgoingFolder.reserve + 4, false), (OutgoingFolder.reserve + 5, true)] {
            let disk = OutgoingFolder(root) { _ in left }
            do {
                _ = try await disk.clean(raw, by: cleaner(), limit: 1000) { _ in }
                XCTAssertTrue(isTaken)
            } catch {
                XCTAssertEqual(error as? FileProblem, .noRoom)
                XCTAssertFalse(isTaken)
            }
        }
    }

    func testWhatIsNotCleanIsNotSent() async throws {
        let raw = try take(try source("a.jpg"), type: "image/jpeg")
        func fails(_ problem: FileProblem, _ cleaner: FileCleaner?, limit: UInt64 = 1000, line: UInt = #line) async {
            do {
                _ = try await clean(raw, cleaner, limit: limit)
                XCTFail("it was taken", line: line)
            } catch {
                XCTAssertEqual(error as? FileProblem, problem, line: line)
            }
        }
        await fails(.unclean, nil)
        await fails(.unclean) { _, _, _ in throw FilePlaceError.unclean }
        await fails(.unreadable) { _, _, _ in throw FilePlaceError.unreadable }
        await fails(.noRoom) { _, _, _ in throw FilePlaceError.noRoom }
        await fails(.unreadable) { _, _, _ in throw CocoaError(.fileReadUnknown) }
        await fails(.unclean) { file, _, _ in
            CleanedFile(url: file, type: "image/jpeg", ending: "jpg", width: 1, height: 1)
        }
        await fails(.unclean, cleaner(to: dirs.root))
        await fails(.empty, cleaner(Data()))
        await fails(.tooLarge(max: 4), cleaner(), limit: 4)
    }

    func testSidesThatTheCoreTakes() {
        XCTAssertNotNil(StagedFile.Sides(1, 10_000))
        for (width, height) in [(0, 1), (1, 0), (-1, 1), (10_001, 1), (1, 10_001)] {
            XCTAssertNil(StagedFile.Sides(width, height))
        }
    }

    // What goes

    func testAFolderGoesAndNothingElse() async throws {
        let file = try take(try source())
        await disk.remove(dirs.texts)
        XCTAssertTrue(FileManager.default.fileExists(atPath: dirs.texts.path), "not one of ours")
        await disk.remove(root)
        XCTAssertEqual(left.count, 1)
        await disk.remove(file.folder)
        XCTAssertEqual(left.count, 0)
    }

    /// The core goes on with nothing of an earlier process.
    func testAStartSweepsWhatIsLeft() async throws {
        let given = try source()
        _ = try take(given)
        let half = root.appendingPathComponent("\(UUID().uuidString).new", isDirectory: true)
        try FileManager.default.createDirectory(at: half, withIntermediateDirectories: true)
        disk = OutgoingFolder(root)
        let own = try take(given)
        try await disk.sweep()
        XCTAssertEqual(left, [own.folder.lastPathComponent], "not one of this process")
        try await OutgoingFolder(dirs.root.appendingPathComponent("none")).sweep()
    }

    #if canImport(Darwin)
        /// The copy of a file that is locked for changes is not.
        func testAFileThatIsLocked() async throws {
            let given = try source()
            XCTAssertEqual(chflags(given.path, UInt32(UF_IMMUTABLE)), 0)
            defer { _ = chflags(given.path, 0) }
            let file = try take(given)
            await disk.remove(file.folder)
            XCTAssertEqual(left.count, 0)
        }

        func testOneThatDoesNotGoKeepsNoOther() async throws {
            let given = try source()
            let files = try (0..<4).map { _ in try take(given) }
            let locked = [files[0].url, files[2].url]
            for file in locked { XCTAssertEqual(chflags(file.path, UInt32(UF_IMMUTABLE)), 0) }
            defer { for file in locked { _ = chflags(file.path, 0) } }
            do {
                try await OutgoingFolder(root).sweep()
                XCTFail("nobody hears of it")
            } catch {}
            XCTAssertEqual(left.count, 2)
        }
    #endif

    /// A link would be followed by whoever sends it.
    func testALinkThatTakesThePlaceOfTheFile() throws {
        let given = try source()
        let other = try source("other")
        fails(.unreadable) {
            try take(
                given,
                by: OutgoingFolder(root) { _ in
                    try? FileManager.default.removeItem(at: given)
                    try? FileManager.default.createSymbolicLink(at: given, withDestinationURL: other)
                    return nil
                })
        }
    }

    func testAFileThatGrowsBehindTheLook() throws {
        let given = try source()
        fails(.tooLarge(max: 10)) {
            try take(
                given, limit: 10,
                by: OutgoingFolder(root) { _ in
                    try? Data(count: 11).write(to: given)
                    return nil
                })
        }
    }

    func testNothingOfAFileIsPrinted() throws {
        let file = try take(try source("secret-name.pdf"))
        var printed = ""
        dump(file, to: &printed)
        dump(disk, to: &printed)
        dump(FileOrigin.file(file.url), to: &printed)
        printed += "\(file)" + String(reflecting: file) + "\(disk!)" + String(reflecting: disk)
        XCTAssertFalse(printed.contains("secret-name"))
        XCTAssertFalse(printed.contains(file.folder.lastPathComponent))
    }
}
