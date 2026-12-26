import Foundation
import XCTest

@testable import RustketApp

final class HostFoldersTests: XCTestCase {
    private func excluded(_ path: String) throws -> Bool? {
        // A new URL each time: one keeps the values it has read.
        try URL(fileURLWithPath: path, isDirectory: true)
            .resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
    }

    func testTheOfflineCopiesStayOutOfTheBackup() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("rustket-tests-\(UUID().uuidString)", isDirectory: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        let support = root.appendingPathComponent("support", isDirectory: true)
        let caches = root.appendingPathComponent("caches", isDirectory: true)

        let dirs = try HostFolders.make(support: support, caches: caches)
        XCTAssertEqual(dirs.configDir, support.path + "/rustket")
        XCTAssertEqual(dirs.dataDir, support.path + "/rustket")
        XCTAssertEqual(dirs.cacheDir, caches.path + "/rustket")
        XCTAssertEqual(try excluded(dirs.dataDir + "/offline"), true)
        XCTAssertEqual(HostFolders.texts(dirs).path, support.path + "/rustket/composer")
        XCTAssertEqual(try excluded(HostFolders.texts(dirs).path), true)
        XCTAssertNotEqual(try excluded(dirs.dataDir), true)

        // A start finds what the last one left, also a folder that lost the flag.
        let kept = URL(fileURLWithPath: dirs.dataDir + "/offline/server/state.json")
        try FileManager.default.createDirectory(at: kept.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("{}".utf8).write(to: kept)
        var offline = URL(fileURLWithPath: dirs.dataDir + "/offline", isDirectory: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = false
        try offline.setResourceValues(values)
        XCTAssertNotEqual(try excluded(offline.path), true)

        XCTAssertEqual(try HostFolders.make(support: support, caches: caches), dirs)
        XCTAssertEqual(try excluded(offline.path), true)
        XCTAssertTrue(FileManager.default.fileExists(atPath: kept.path))
    }
}
