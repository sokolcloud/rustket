import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Deletes nothing until its gate is open.
struct HeldOutgoing: OutgoingDisk {
    let disk: OutgoingFolder
    let gate = Gate()

    func take(_ origin: FileOrigin, name: String?, type: String?, limit: UInt64) throws -> StagedFile {
        try disk.take(origin, name: name, type: type, limit: limit)
    }
    func clean(
        _ file: StagedFile, by cleaner: FileCleaner?, limit: UInt64, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> StagedFile { try await disk.clean(file, by: cleaner, limit: limit, progress: progress) }
    func remove(_ folder: URL) async {
        await gate.pass()
        await disk.remove(folder)
    }
    func sweep(now: Date) async throws { try await disk.sweep(now: now) }
}

/// A whole app over fakes with a real folder for the files that are to be sent. After each test none is left there.
@MainActor
class SendFilesTestCase: WritingAppTestCase {
    private var dirs: TempDirs!
    private(set) var folder: URL!

    override func setUp() async throws {
        dirs = try TempDirs()
        folder = dirs.root.appendingPathComponent("outgoing", isDirectory: true)
        outgoing = OutgoingFolder(folder)
        cleaner = cleans()
        try await super.setUp()
    }

    override func tearDown() async throws {
        try await super.tearDown()
        XCTAssertEqual(folders.count, 0, "no file outlives the app")
        dirs.remove()
    }

    var account: AccountModel { app.accounts[0] }

    /// Of the files that are to be sent.
    var folders: [String] { (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? [] }

    func source(_ name: String, _ words: String = "words") throws -> URL {
        let file = dirs.root.appendingPathComponent(name)
        try Data(words.utf8).write(to: file)
        return file
    }

    /// Makes another file once the gate is open.
    func cleans(_ gate: Gate? = nil) -> FileCleaner {
        { _, folder, progress in
            progress(0.5)
            await gate?.pass()
            try Task.checkCancellation()
            let made = folder.appendingPathComponent("\(UUID().uuidString).jpg")
            try Data("clean".utf8).write(to: made)
            return CleanedFile(url: made, type: "image/jpeg", ending: "jpg", width: 40, height: 30)
        }
    }

    /// The person chooses these files, and the system brings them.
    func choose(
        _ names: String..., from source: FileSource = .files, in sheet: SendSheet, waits: Bool = true
    ) async throws {
        try await choose(names, from: source, in: sheet, waits: waits)
    }

    func choose(
        _ names: [String], from source: FileSource = .files, in sheet: SendSheet, waits: Bool = true
    ) async throws {
        let seats = sheet.expect(names.count, from: source)
        XCTAssertEqual(seats.count, names.count)
        for (seat, name) in zip(seats, names) {
            let file = try self.source(name)
            // As the system's handler, which has the file only until it returns.
            await Task.detached {
                seat.take(file, type: nil)
                try? FileManager.default.removeItem(at: file)
            }.value
        }
        if waits { try await waitUntil("prepared") { !sheet.files.contains(where: \.isPreparing) } }
    }

    func tap(_ sheet: SendSheet) { sheet.send(sheet.button) }

    /// The button takes a tap again.
    func rested(_ sheet: SendSheet) async throws {
        clock.advance(by: FieldTap.rest)
        try await waitUntil("rested") { sheet.restsUntil == nil }
    }

    func sent(_ sheet: SendSheet) async throws { try await waitUntil("sent") { !sheet.isSending } }

    func gone(_ count: Int = 0) async throws {
        try await waitUntil("the folders gone, there are \(folders.count)") { folders.count == count }
    }

    func show(_ header: RoomHeader, in room: FakeRoom, _ model: RoomModel) async throws {
        try room.publish(Records.changed(room.snapshot(), header: header))
        try await waitUntil("the header") { model.newest?.header == header }
    }

    static let network = UploadState.failed(error: ErrorInfo(kind: .network, reason: nil))
}
