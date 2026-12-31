import Foundation
import RustketCore

#if canImport(AVFoundation)
    import AVFoundation
#endif
#if canImport(CoreGraphics)
    import CoreGraphics
#endif

#if canImport(AVFoundation)
    extension LocalFile {
        /// Read as the server's type says, since the core's name for it says nothing; what it names elsewhere is not
        /// asked for.
        public var film: AVURLAsset {
            var options: [String: Any] = [
                AVURLAssetReferenceRestrictionsKey: AVAssetReferenceRestrictions.forbidAll.rawValue
            ]
            if let type { options[AVURLAssetOverrideMIMETypeKey] = type }
            return AVURLAsset(url: URL(fileURLWithPath: path), options: options)
        }
    }
#endif

/// What is done on the disk with a loaded file.
protocol FileDisk: Sendable {
    func isThere(_ path: String) -> Bool
    /// At most so many bytes from its start; nil: it is not there.
    func start(of path: String, _ count: Int) async -> Data?
    /// All of it, without reading it into memory; nil: it is not there.
    func whole(_ path: String) async -> Data?
    /// Whether the system can read it as a PDF, also with a password still to be given.
    func isReadablePDF(_ path: String) async -> Bool
    /// Whether the system plays it as a film.
    func isFilm(_ file: LocalFile) async -> Bool
    /// A copy of this name in a folder of its own.
    func copy(_ path: String, as name: String) async throws -> URL
    /// With its folder.
    func remove(_ copy: URL) async
    /// All copies.
    func sweep() async throws
}

/// Of a model without a disk.
struct NoDisk: FileDisk {
    func isThere(_ path: String) -> Bool { false }
    func start(of path: String, _ count: Int) async -> Data? { nil }
    func whole(_ path: String) async -> Data? { nil }
    func isReadablePDF(_ path: String) async -> Bool { false }
    func isFilm(_ file: LocalFile) async -> Bool { false }
    func copy(_ path: String, as name: String) async throws -> URL { throw FfiError.Storage(failure: .other) }
    func remove(_ copy: URL) async {}
    func sweep() async throws {}
}

/// A folder of the app for the copies that are shared: `<folder>/<random>/<name>`.
actor SharedFolder: FileDisk {
    private let folder: URL

    init(_ folder: URL) { self.folder = folder }

    /// A link is no file of the core.
    nonisolated func isThere(_ path: String) -> Bool {
        var info = stat()
        return lstat(path, &info) == 0 && info.st_mode & S_IFMT == S_IFREG
    }

    nonisolated func start(of path: String, _ count: Int) async -> Data? {
        guard isThere(path), let handle = FileHandle(forReadingAtPath: path) else { return nil }
        defer { try? handle.close() }
        return try? handle.read(upToCount: count) ?? Data()
    }

    nonisolated func whole(_ path: String) async -> Data? {
        guard isThere(path) else { return nil }
        return try? Data(contentsOf: URL(fileURLWithPath: path), options: .alwaysMapped)
    }

    nonisolated func isReadablePDF(_ path: String) async -> Bool {
        guard isThere(path) else { return false }
        #if canImport(CoreGraphics)
            return CGPDFDocument(URL(fileURLWithPath: path) as CFURL) != nil
        #else
            return true
        #endif
    }

    nonisolated func isFilm(_ file: LocalFile) async -> Bool {
        guard isThere(file.path) else { return false }
        #if canImport(AVFoundation)
            return (try? await file.film.load(.isPlayable)) == true
        #else
            return true
        #endif
    }

    func copy(_ path: String, as name: String) throws -> URL {
        guard isThere(path) else { throw FfiError.Storage(failure: .other) }
        let own = folder.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let copy = own.appendingPathComponent(name, isDirectory: false)
        do {
            try FileManager.default.createDirectory(at: own, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: URL(fileURLWithPath: path), to: copy)
            return copy
        } catch {
            try? FileManager.default.removeItem(at: own)
            throw Self.failure(error)
        }
    }

    /// The system's error has the path in it.
    static func failure(_ error: any Error) -> FfiError {
        .Storage(failure: (error as? CocoaError)?.code == .fileWriteOutOfSpace ? .full : .other)
    }

    func remove(_ copy: URL) {
        let own = copy.deletingLastPathComponent()
        guard own.deletingLastPathComponent().standardizedFileURL.path == folder.standardizedFileURL.path else {
            return
        }
        try? FileManager.default.removeItem(at: own)
    }

    func sweep() throws {
        guard FileManager.default.fileExists(atPath: folder.path) else { return }
        do { try FileManager.default.removeItem(at: folder) } catch { throw FfiError.Storage(failure: .other) }
    }
}

/// The copies that one account has given out. None outlives its sheet or the session.
@MainActor
final class SharedCopies {
    private let disk: any FileDisk
    private var copies: Set<URL> = []
    /// Another one after each end of a session.
    private var session = 0

    init(_ disk: any FileDisk) { self.disk = disk }

    func make(_ file: LocalFile, as name: String) async throws -> URL {
        let session = session
        let copy = try await copied(file, as: name)
        guard session == self.session else {
            await disk.remove(copy)
            throw FfiError.Cancelled
        }
        copies.insert(copy)
        return copy
    }

    /// A disk can refuse a name that is not too long: one with many marks on one letter.
    private func copied(_ file: LocalFile, as name: String) async throws -> URL {
        do {
            return try await disk.copy(file.path, as: name)
        } catch FfiError.Storage(failure: .other) {
            return try await disk.copy(file.path, as: CopyName.plain(name, type: file.type))
        }
    }

    func remove(_ copy: URL) {
        guard copies.remove(copy) != nil else { return }
        Task { [disk] in await disk.remove(copy) }
    }

    func drop() {
        session += 1
        for copy in copies { remove(copy) }
    }
}

extension SharedCopies: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension SharedFolder: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// What the rooms of an account share for its files.
struct AccountFiles {
    let id = UUID()
    let downloads: Downloads
    let copies: SharedCopies
    let disk: any FileDisk
    /// The app's.
    let sounds: SoundModel
    let outgoing: OutgoingFiles
}

extension AccountFiles {
    /// Of a room that is opened without an account's model.
    @MainActor
    static func own(
        _ calls: any AccountCalls, _ tracker: CallTracker, _ clock: ModelClock,
        _ log: @escaping @Sendable (String) -> Void
    ) -> AccountFiles {
        let disk = NoDisk()
        return AccountFiles(
            downloads: Downloads(calls: calls, tracker: tracker, clock: clock, disk: disk, log: log),
            copies: SharedCopies(disk), disk: disk, sounds: SoundModel(nil),
            outgoing: OutgoingFiles(tracker: tracker, clock: clock, log: log))
    }
}
